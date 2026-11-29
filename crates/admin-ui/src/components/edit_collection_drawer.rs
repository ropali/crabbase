use crate::api::client::ApiClient;
use crate::models::collection::{Collection, UpdateCollectionRequest};
use web_sys::HtmlInputElement;
use yew::prelude::*;

#[derive(Debug, Clone, PartialEq)]
pub struct CustomField {
    pub id: usize,
    pub name: String,
    pub data_type: String,
    pub required: bool,
    pub expanded: bool,
    pub min_len: Option<usize>,
    pub max_len: Option<usize>,
    pub validation_pattern: String,
    pub autogenerate_pattern: String,
    pub min_val: Option<f64>,
    pub max_val: Option<f64>,
    pub help_text: String,
    pub presentable: bool,
    pub hidden: bool,
    pub related_to: Option<String>,
    pub min_count: Option<usize>,
    pub max_count: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CustomIndex {
    pub id: usize,
    pub fields: String,
    pub unique: bool,
}

#[derive(Properties, PartialEq)]
pub struct EditCollectionDrawerProps {
    pub collection: Collection,
    pub on_close: Callback<()>,
    pub on_success: Callback<Collection>,
    pub on_deleted: Callback<()>,
}

#[function_component(EditCollectionDrawer)]
pub fn edit_collection_drawer(props: &EditCollectionDrawerProps) -> Html {
    let name = use_state(|| props.collection.name.clone());
    let collection_type = use_state(|| props.collection.collection_type.clone());
    let active_tab = use_state(|| "fields".to_string());
    let error_msg = use_state(|| None::<String>);
    let is_menu_open = use_state(|| false);

    let fields = use_state(|| Vec::<CustomField>::new());
    let next_field_id = use_state(|| 0usize);

    let indexes = use_state(|| Vec::<CustomIndex>::new());

    let available_collections = use_state(Vec::<Collection>::new);

    // API Rules states
    let list_rule = use_state(|| "public".to_string());
    let list_expr = use_state(|| "".to_string());
    let view_rule = use_state(|| "public".to_string());
    let view_expr = use_state(|| "".to_string());
    let create_rule = use_state(|| "admin".to_string());
    let create_expr = use_state(|| "".to_string());
    let update_rule = use_state(|| "admin".to_string());
    let update_expr = use_state(|| "".to_string());
    let delete_rule = use_state(|| "admin".to_string());
    let delete_expr = use_state(|| "".to_string());

    // Initialize from props.collection
    {
        let name = name.clone();
        let collection_type = collection_type.clone();
        let fields = fields.clone();
        let next_field_id = next_field_id.clone();
        let list_rule = list_rule.clone();
        let list_expr = list_expr.clone();
        let view_rule = view_rule.clone();
        let view_expr = view_expr.clone();
        let create_rule = create_rule.clone();
        let create_expr = create_expr.clone();
        let update_rule = update_rule.clone();
        let update_expr = update_expr.clone();
        let delete_rule = delete_rule.clone();
        let delete_expr = delete_expr.clone();
        let collection = props.collection.clone();
        use_effect_with(collection, move |col| {
            name.set(col.name.clone());
            collection_type.set(col.collection_type.clone());

            let parsed_fields = col
                .fields
                .iter()
                .enumerate()
                .map(|(id, f)| CustomField {
                    id,
                    name: f.name.clone(),
                    data_type: f.data_type.clone(),
                    required: f.required,
                    expanded: false,
                    min_len: if f.data_type == "Text" || f.data_type == "PlainText" {
                        f.min
                    } else {
                        None
                    },
                    max_len: if f.data_type == "Text" || f.data_type == "PlainText" {
                        f.max
                    } else {
                        None
                    },
                    validation_pattern: f.pattern.clone().unwrap_or_default(),
                    autogenerate_pattern: "".to_string(),
                    min_val: if f.data_type == "Number" {
                        f.min.map(|v| v as f64)
                    } else {
                        None
                    },
                    max_val: if f.data_type == "Number" {
                        f.max.map(|v| v as f64)
                    } else {
                        None
                    },
                    help_text: "".to_string(),
                    presentable: f.presentable,
                    hidden: f.hidden,
                    related_to: f.related_to.clone(),
                    min_count: if f.data_type == "Relation" || f.data_type == "File" {
                        f.min
                    } else {
                        None
                    },
                    max_count: if f.data_type == "Relation" || f.data_type == "File" {
                        f.max
                    } else {
                        None
                    },
                })
                .collect::<Vec<_>>();
            let len = parsed_fields.len();
            fields.set(parsed_fields);
            next_field_id.set(len);

            let map_rule = |rule: &Option<String>, default_type: &str| match rule {
                None => (default_type.to_string(), "".to_string()),
                Some(s) if s.is_empty() => ("public".to_string(), "".to_string()),
                Some(s) if s == "public" => ("public".to_string(), "".to_string()),
                Some(s) if s == "admin" => ("admin".to_string(), "".to_string()),
                Some(s) => ("custom".to_string(), s.clone()),
            };

            let (lr_type, lr_expr) = map_rule(&col.list_rule, "public");
            list_rule.set(lr_type);
            list_expr.set(lr_expr);

            let (vr_type, vr_expr) = map_rule(&col.view_rule, "public");
            view_rule.set(vr_type);
            view_expr.set(vr_expr);

            let (cr_type, cr_expr) = map_rule(&col.create_rule, "admin");
            create_rule.set(cr_type);
            create_expr.set(cr_expr);

            let (ur_type, ur_expr) = map_rule(&col.update_rule, "admin");
            update_rule.set(ur_type);
            update_expr.set(ur_expr);

            let (dr_type, dr_expr) = map_rule(&col.delete_rule, "admin");
            delete_rule.set(dr_type);
            delete_expr.set(dr_expr);

            || ()
        });
    }

    {
        let available_collections = available_collections.clone();
        use_effect_with((), move |_| {
            wasm_bindgen_futures::spawn_local(async move {
                let client = ApiClient::default();
                if let Ok(res) = client.get_collections().await {
                    available_collections.set(res.items);
                }
            });
            || ()
        });
    }

    let on_close_click = {
        let on_close = props.on_close.clone();
        Callback::from(move |_| {
            on_close.emit(());
        })
    };

    let on_drawer_click = Callback::from(|e: MouseEvent| {
        e.stop_propagation();
    });

    let toggle_menu = {
        let is_menu_open = is_menu_open.clone();
        Callback::from(move |e: MouseEvent| {
            e.stop_propagation();
            is_menu_open.set(!*is_menu_open);
        })
    };

    let close_menu = {
        let is_menu_open = is_menu_open.clone();
        Callback::from(move |_| {
            is_menu_open.set(false);
        })
    };

    let handle_truncate = {
        let collection_name = props.collection.name.clone();
        let on_success = props.on_success.clone();
        let collection = props.collection.clone();
        let error_msg = error_msg.clone();
        let is_menu_open = is_menu_open.clone();
        Callback::from(move |e: MouseEvent| {
            e.stop_propagation();
            is_menu_open.set(false);
            let collection_name = collection_name.clone();
            let on_success = on_success.clone();
            let collection = collection.clone();
            let error_msg = error_msg.clone();

            wasm_bindgen_futures::spawn_local(async move {
                let client = ApiClient::default();
                match client.truncate_collection(&collection_name).await {
                    Ok(_) => {
                        error_msg.set(None);
                        on_success.emit(collection);
                    }
                    Err(e) => {
                        error_msg.set(Some(format!("API Error (truncate): {}", e)));
                    }
                }
            });
        })
    };

    let handle_delete = {
        let collection_name = props.collection.name.clone();
        let on_deleted = props.on_deleted.clone();
        let error_msg = error_msg.clone();
        let is_menu_open = is_menu_open.clone();
        Callback::from(move |e: MouseEvent| {
            e.stop_propagation();
            is_menu_open.set(false);
            let collection_name = collection_name.clone();
            let on_deleted = on_deleted.clone();
            let error_msg = error_msg.clone();

            wasm_bindgen_futures::spawn_local(async move {
                let client = ApiClient::default();
                match client.delete_collection(&collection_name).await {
                    Ok(_) => {
                        error_msg.set(None);
                        on_deleted.emit(());
                    }
                    Err(e) => {
                        error_msg.set(Some(format!("API Error (delete): {}", e)));
                    }
                }
            });
        })
    };

    let on_input_name = {
        let name = name.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_unchecked_into();
            name.set(input.value());
        })
    };

    let select_tab = {
        let active_tab = active_tab.clone();
        Callback::from(move |tab: String| {
            active_tab.set(tab);
        })
    };

    // Fields Actions
    let add_field = {
        let fields = fields.clone();
        let next_field_id = next_field_id.clone();
        Callback::from(move |_| {
            let mut current = (*fields).clone();
            current.push(CustomField {
                id: *next_field_id,
                name: "".to_string(),
                data_type: "PlainText".to_string(),
                required: false,
                expanded: false,
                min_len: None,
                max_len: None,
                validation_pattern: "".to_string(),
                autogenerate_pattern: "".to_string(),
                min_val: None,
                max_val: None,
                help_text: "".to_string(),
                presentable: true,
                hidden: false,
                related_to: None,
                min_count: None,
                max_count: None,
            });
            fields.set(current);
            next_field_id.set(*next_field_id + 1);
        })
    };

    let remove_field = {
        let fields = fields.clone();
        Callback::from(move |id: usize| {
            let current: Vec<CustomField> =
                (*fields).iter().filter(|f| f.id != id).cloned().collect();
            fields.set(current);
        })
    };

    let update_field_name = {
        let fields = fields.clone();
        Callback::from(move |(id, new_name): (usize, String)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            name: new_name.clone(),
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_type = {
        let fields = fields.clone();
        Callback::from(move |(id, new_type): (usize, String)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            data_type: new_type.clone(),
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_required = {
        let fields = fields.clone();
        Callback::from(move |(id, req): (usize, bool)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            required: req,
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let toggle_field_expand = {
        let fields = fields.clone();
        Callback::from(move |id: usize| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            expanded: !f.expanded,
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_min_len = {
        let fields = fields.clone();
        Callback::from(move |(id, val): (usize, Option<usize>)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            min_len: val,
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_max_len = {
        let fields = fields.clone();
        Callback::from(move |(id, val): (usize, Option<usize>)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            max_len: val,
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_validation = {
        let fields = fields.clone();
        Callback::from(move |(id, val): (usize, String)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            validation_pattern: val.clone(),
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_autogenerate = {
        let fields = fields.clone();
        Callback::from(move |(id, val): (usize, String)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            autogenerate_pattern: val.clone(),
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_min_val = {
        let fields = fields.clone();
        Callback::from(move |(id, val): (usize, Option<f64>)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            min_val: val,
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_max_val = {
        let fields = fields.clone();
        Callback::from(move |(id, val): (usize, Option<f64>)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            max_val: val,
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_help_text = {
        let fields = fields.clone();
        Callback::from(move |(id, val): (usize, String)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            help_text: val.clone(),
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_presentable = {
        let fields = fields.clone();
        Callback::from(move |(id, val): (usize, bool)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            presentable: val,
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_hidden = {
        let fields = fields.clone();
        Callback::from(move |(id, val): (usize, bool)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            hidden: val,
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_related_to = {
        let fields = fields.clone();
        Callback::from(move |(id, val): (usize, Option<String>)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            related_to: val.clone(),
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_min_count = {
        let fields = fields.clone();
        Callback::from(move |(id, val): (usize, Option<usize>)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            min_count: val,
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    let update_field_max_count = {
        let fields = fields.clone();
        Callback::from(move |(id, val): (usize, Option<usize>)| {
            let current: Vec<CustomField> = (*fields)
                .iter()
                .map(|f| {
                    if f.id == id {
                        CustomField {
                            max_count: val,
                            ..f.clone()
                        }
                    } else {
                        f.clone()
                    }
                })
                .collect();
            fields.set(current);
        })
    };

    // Form Submission
    let on_submit = {
        let original_name = props.collection.name.clone();
        let name = name.clone();
        let fields = fields.clone();
        let indexes = indexes.clone();
        let list_rule = list_rule.clone();
        let list_expr = list_expr.clone();
        let view_rule = view_rule.clone();
        let view_expr = view_expr.clone();
        let create_rule = create_rule.clone();
        let create_expr = create_expr.clone();
        let update_rule = update_rule.clone();
        let update_expr = update_expr.clone();
        let delete_rule = delete_rule.clone();
        let delete_expr = delete_expr.clone();
        let on_success = props.on_success.clone();
        let error_msg = error_msg.clone();
        let original_fields = props.collection.fields.clone();

        Callback::from(move |_| {
            let name_val = (*name).clone();
            let fields_val = (*fields).clone();
            let indexes_val = (*indexes).clone();
            let list_rule_val = (*list_rule).clone();
            let list_expr_val = (*list_expr).clone();
            let view_rule_val = (*view_rule).clone();
            let view_expr_val = (*view_expr).clone();
            let create_rule_val = (*create_rule).clone();
            let create_expr_val = (*create_expr).clone();
            let update_rule_val = (*update_rule).clone();
            let update_expr_val = (*update_expr).clone();
            let delete_rule_val = (*delete_rule).clone();
            let delete_expr_val = (*delete_expr).clone();
            let on_success = on_success.clone();
            let error_msg = error_msg.clone();
            let original_name = original_name.clone();
            let original_fields = original_fields.clone();

            if name_val.is_empty() {
                error_msg.set(Some("Collection name is required".to_string()));
                return;
            }

            for f in &fields_val {
                if !f.name.is_empty() && f.data_type == "Relation" {
                    if f.related_to.is_none() || f.related_to.as_ref().unwrap().is_empty() {
                        error_msg.set(Some(format!(
                            "Field '{}' of type Relation must specify a related collection",
                            f.name
                        )));
                        return;
                    }
                }
                if f.data_type == "Relation" || f.data_type == "File" {
                    if let (Some(min), Some(max)) = (f.min_count, f.max_count) {
                        if min > max {
                            error_msg.set(Some(format!(
                                "Field '{}' min items must be less than or equal to max items",
                                f.name
                            )));
                            return;
                        }
                    }
                }
            }

            wasm_bindgen_futures::spawn_local(async move {
                let client = ApiClient::default();

                let index_field_names: std::collections::HashSet<String> = indexes_val
                    .iter()
                    .flat_map(|idx| idx.fields.split(',').map(|s| s.trim().to_string()))
                    .collect();

                let columns = fields_val
                    .into_iter()
                    .filter(|f| !f.name.is_empty())
                    .map(|f| {
                        let is_indexed = index_field_names.contains(&f.name);
                        let (min, max) = match f.data_type.as_str() {
                            "Text" | "PlainText" => (f.min_len, f.max_len),
                            "Number" => {
                                (f.min_val.map(|v| v as usize), f.max_val.map(|v| v as usize))
                            }
                            "Relation" | "File" => (f.min_count, f.max_count),
                            _ => (None, None),
                        };
                        let pattern = if f.validation_pattern.is_empty() {
                            None
                        } else {
                            Some(f.validation_pattern.clone())
                        };
                        let original = original_fields.iter().find(|of| of.name == f.name);
                        crate::models::collection::Field {
                            name: f.name,
                            data_type: f.data_type,
                            index: is_indexed,
                            related_to: f.related_to,
                            required: f.required,
                            hidden: f.hidden,
                            presentable: f.presentable,
                            min,
                            max,
                            pattern,
                            max_size: original.and_then(|of| of.max_size),
                            mime_types: original.and_then(|of| of.mime_types.clone()),
                        }
                    })
                    .collect::<Vec<_>>();

                let rule_to_payload = |r_type: &str, r_expr: &str| match r_type {
                    "public" => Some("".to_string()),
                    "admin" => Some("admin".to_string()),
                    _ => Some(r_expr.to_string()),
                };

                let payload = UpdateCollectionRequest {
                    name: Some(name_val),
                    columns: Some(columns),
                    list_rule: rule_to_payload(&list_rule_val, &list_expr_val),
                    view_rule: rule_to_payload(&view_rule_val, &view_expr_val),
                    create_rule: rule_to_payload(&create_rule_val, &create_expr_val),
                    update_rule: rule_to_payload(&update_rule_val, &update_expr_val),
                    delete_rule: rule_to_payload(&delete_rule_val, &delete_expr_val),
                };

                match client.update_collection(&original_name, payload).await {
                    Ok(updated_col) => {
                        error_msg.set(None);
                        on_success.emit(updated_col);
                    }
                    Err(e) => {
                        error_msg.set(Some(format!("API Error: {}", e)));
                    }
                }
            });
        })
    };

    html! {
        <div onclick={on_close_click.clone()} class="absolute inset-0 drawer-mask z-40 flex justify-end">
            <section onclick={on_drawer_click} class="w-drawer_width bg-white h-full shadow-2xl flex flex-col animate-slide-in-right duration-300 relative border-l border-outline-variant">
                <header class="px-6 py-4 flex justify-between items-center border-b border-outline-variant">
                    <div class="flex items-center gap-3 relative">
                        <div>
                            <button onclick={toggle_menu} class="p-1 hover:bg-surface-container rounded transition-colors text-on-surface-variant flex items-center">
                                <span class="material-symbols-outlined">{"more_vert"}</span>
                            </button>
                            {
                                if *is_menu_open {
                                    html! {
                                        <>
                                            <div onclick={close_menu} class="fixed inset-0 z-40"></div>
                                            <div class="absolute left-0 mt-2 w-48 bg-white border border-outline-variant rounded-lg shadow-lg py-1 z-50 animate-in fade-in slide-in-from-top-2 duration-200">
                                                <button onclick={handle_truncate} class="w-full text-left px-4 py-2 text-body-sm font-body-sm text-on-surface hover:bg-surface-container transition-colors flex items-center gap-2">
                                                    <span class="material-symbols-outlined text-[18px]">{"mop"}</span>
                                                    {"Truncate collection"}
                                                </button>
                                                <button onclick={handle_delete} class="w-full text-left px-4 py-2 text-body-sm font-body-sm text-error hover:bg-error/5 transition-colors flex items-center gap-2">
                                                    <span class="material-symbols-outlined text-[18px]">{"delete"}</span>
                                                    {"Delete collection"}
                                                </button>
                                            </div>
                                        </>
                                    }
                                } else {
                                    html! {}
                                }
                            }
                        </div>
                        <h2 class="font-headline-md text-headline-md text-on-surface font-bold">{"Edit collection"}</h2>
                    </div>
                    <button onclick={on_close_click.clone()} class="p-1 hover:bg-surface-container rounded transition-colors text-on-surface-variant">
                        <span class="material-symbols-outlined">{"close"}</span>
                    </button>
                </header>

                <div class="flex-1 overflow-y-auto px-6 py-6 flex flex-col gap-8 custom-scrollbar">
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
                    <div class="bg-surface-container-low p-4 rounded-lg industrial-border relative">
                        <div class="flex items-center justify-between mb-2">
                            <label class="font-label-xs text-label-xs uppercase tracking-wider text-on-surface-variant flex items-center gap-1">
                                {"Name"} <span class="text-error">{"*"}</span>
                            </label>

                            <div class="relative">
                                <div class="flex items-center gap-2 bg-surface-container-low border border-outline-variant px-3 py-1 rounded text-xs font-bold text-on-surface-variant cursor-not-allowed">
                                    <span>{format!("Type: {}", *collection_type)}</span>
                                </div>
                            </div>
                        </div>
                        <input oninput={on_input_name} value={(*name).clone()} class="w-full bg-white border border-outline-variant rounded p-3 font-code-md text-code-md focus:ring-primary focus:border-primary placeholder:text-on-surface-variant/40 outline-none" placeholder="e.g. posts" type="text"/>
                    </div>

                    <div>
                        <div class="flex gap-1 border-b border-outline-variant">
                            <button onclick={select_tab.reform(|_| "fields".to_string())} class={classes!("px-8", "py-3", "font-label-xs", "text-label-xs", "uppercase", "tracking-widest", if *active_tab == "fields" { "text-primary border-b-2 border-primary bg-surface-container-lowest font-bold" } else { "text-on-surface-variant hover:bg-surface-container-low transition-colors" })}>
                                {"Fields"}
                            </button>
                            <button onclick={select_tab.reform(|_| "rules".to_string())} class={classes!("px-8", "py-3", "font-label-xs", "text-label-xs", "uppercase", "tracking-widest", if *active_tab == "rules" { "text-primary border-b-2 border-primary bg-surface-container-lowest font-bold" } else { "text-on-surface-variant hover:bg-surface-container-low transition-colors" })}>
                                {"API rules"}
                            </button>
                        </div>

                        {
                            if *active_tab == "fields" {
                                html! {
                                    <>
                                        <div class="mt-6 flex flex-col gap-2">
                                            <div class="flex items-center gap-4 bg-surface-container-low p-3 rounded industrial-border opacity-70 group">
                                                <span class="material-symbols-outlined text-on-surface-variant/60">{"text_fields"}</span>
                                                <div class="flex-1">
                                                    <span class="font-code-md text-code-md">{"id"}</span>
                                                    <span class="ml-2 px-1.5 py-0.5 bg-surface-container-high text-on-surface-variant rounded text-[9px] uppercase font-bold">{"Required"}</span>
                                                </div>
                                                <div class="flex items-center gap-2">
                                                    <div class="text-[11px] font-bold text-on-surface-variant bg-white px-2 py-1 border border-outline-variant rounded flex items-center gap-1">
                                                        {"System"}
                                                    </div>
                                                    <span class="material-symbols-outlined text-on-surface-variant/40">{"settings"}</span>
                                                </div>
                                            </div>

                                            {
                                                if *collection_type == "Auth" {
                                                    html! {
                                                        <>
                                                            <div class="flex items-center gap-3 bg-surface-container-low p-3 rounded industrial-border opacity-7group">
                                                                <span class="material-symbols-outlined text-on-surface-variant/60">{"text_fields"}</span>
                                                                <input type="text" value="password" disabled=true class="flex-1 min-w-0 bg-transparent border-b border-dashed border-outline-variant py-0.5 font-code-md text-code-md text-on-surface-variant/60" />
                                                                <div class="flex items-center gap-3">
                                                                    <select disabled=true class="bg-surface-container-low border border-outline-variant px-2 py-1 rounded text-[11px] font-bold text-on-surface-variant/60 cursor-not-allowed focus:outline-none">
                                                                        <option selected=true>{"Text"}</option>
                                                                    </select>
                                                                    <button disabled=true class="px-2 py-1 border rounded text-[10px] font-bold bg-primary-container/20 border-primary text-primary cursor-not-allowed">
                                                                        {"REQ"}
                                                                    </button>
                                                                    <div class="text-[11px] font-bold text-on-surface-variant bg-white px-2 py-1 border border-outline-variant rounded">
                                                                        {"Auth"}
                                                                    </div>
                                                                </div>
                                                            </div>
                                                            <div class="flex items-center gap-3 bg-white p-3 rounded industrial-border opacity-70">
                                                                <span class="material-symbols-outlined text-on-surface-variant/60">{"text_fields"}</span>
                                                                <input type="text" value="email" disabled=true class="flex-1 min-w-0 bg-transparent border-b border-dashed border-outline-variant py-0.5 font-code-md text-code-md text-on-surface-variant/60" />
                                                                <div class="flex items-center gap-3">
                                                                    <select disabled=true class="bg-surface-container-low border border-outline-variant px-2 py-1 rounded text-[11px] font-bold text-on-surface-variant/60 cursor-not-allowed focus:outline-none">
                                                                        <option selected=true>{"Text"}</option>
                                                                    </select>
                                                                    <button disabled=true class="px-2 py-1 border rounded text-[10px] font-bold bg-primary-container/20 border-primary text-primary cursor-not-allowed">
                                                                        {"REQ"}
                                                                    </button>
                                                                    <div class="text-[11px] font-bold text-on-surface-variant bg-white px-2 py-1 border border-outline-variant rounded">
                                                                        {"Auth"}
                                                                    </div>
                                                                </div>
                                                            </div>
                                                            <div class="flex items-center gap-3 bg-white p-3 rounded industrial-border opacity-70">
                                                                <span class="material-symbols-outlined text-on-surface-variant/60">{"check_box"}</span>
                                                                <input type="text" value="emailVisibility" disabled=true class="flex-1 min-w-0 bg-transparent border-b border-dashed border-outline-variant py-0.5 font-code-md text-code-md text-on-surface-variant/60" />
                                                                <div class="flex items-center gap-3">
                                                                    <select disabled=true class="bg-surface-container-low border border-outline-variant px-2 py-1 rounded text-[11px] font-bold text-on-surface-variant/60 cursor-not-allowed focus:outline-none">
                                                                        <option selected=true>{"Bool"}</option>
                                                                    </select>
                                                                    <button disabled=true class="px-2 py-1 border rounded text-[10px] font-bold bg-transparent border-outline-variant text-on-surface-variant/60 cursor-not-allowed">
                                                                        {"REQ"}
                                                                    </button>
                                                                    <div class="text-[11px] font-bold text-on-surface-variant bg-white px-2 py-1 border border-outline-variant rounded">
                                                                        {"Auth"}
                                                                    </div>
                                                                </div>
                                                            </div>
                                                            <div class="flex items-center gap-3 bg-white p-3 rounded industrial-border opacity-70">
                                                                <span class="material-symbols-outlined text-on-surface-variant/60">{"check_box"}</span>
                                                                <input type="text" value="verified" disabled=true class="flex-1 min-w-0 bg-transparent border-b border-dashed border-outline-variant py-0.5 font-code-md text-code-md text-on-surface-variant/60" />
                                                                <div class="flex items-center gap-3">
                                                                    <select disabled=true class="bg-surface-container-low border border-outline-variant px-2 py-1 rounded text-[11px] font-bold text-on-surface-variant/60 cursor-not-allowed focus:outline-none">
                                                                        <option selected=true>{"Bool"}</option>
                                                                    </select>
                                                                    <button disabled=true class="px-2 py-1 border rounded text-[10px] font-bold bg-transparent border-outline-variant text-on-surface-variant/60 cursor-not-allowed">
                                                                        {"REQ"}
                                                                    </button>
                                                                    <div class="text-[11px] font-bold text-on-surface-variant bg-white px-2 py-1 border border-outline-variant rounded">
                                                                        {"Auth"}
                                                                    </div>
                                                                </div>
                                                            </div>
                                                        </>
                                                    }
                                                } else {
                                                    html! {}
                                                }
                                            }

                                            {
                                                fields.iter().map(|f| {
                                                    let f_id = f.id;
                                                    let f_name = f.name.clone();
                                                    let f_type = f.data_type.clone();
                                                    let f_req = f.required;
                                                    let f_multi = f.min_count.map(|v| v > 1).unwrap_or(false)
                                                        || f.max_count.map(|v| v > 1).unwrap_or(false);

                                                    let on_name_change = {
                                                        let update_field_name = update_field_name.clone();
                                                        Callback::from(move |ev: InputEvent| {
                                                            let input: HtmlInputElement = ev.target_unchecked_into();
                                                            update_field_name.emit((f_id, input.value()));
                                                        })
                                                    };

                                                    let on_type_change = {
                                                        let update_field_type = update_field_type.clone();
                                                        Callback::from(move |ev: Event| {
                                                            let select: web_sys::HtmlSelectElement = ev.target_unchecked_into();
                                                            update_field_type.emit((f_id, select.value()));
                                                        })
                                                    };

                                                    let on_req_toggle = {
                                                        let update_field_required = update_field_required.clone();
                                                        let f_req = f_req;
                                                        Callback::from(move |_: MouseEvent| {
                                                            update_field_required.emit((f_id, !f_req));
                                                        })
                                                    };

                                                    let on_req_change = {
                                                        let update_field_required = update_field_required.clone();
                                                        let f_req = f_req;
                                                        Callback::from(move |_: Event| {
                                                            update_field_required.emit((f_id, !f_req));
                                                        })
                                                    };

                                                    let on_remove = {
                                                        let remove_field = remove_field.clone();
                                                        Callback::from(move |_| {
                                                            remove_field.emit(f_id);
                                                        })
                                                    };

                                                    let on_toggle_expand = {
                                                        let toggle_field_expand = toggle_field_expand.clone();
                                                        Callback::from(move |_| {
                                                            toggle_field_expand.emit(f_id);
                                                        })
                                                    };

                                                    let on_min_len_change = {
                                                        let update_field_min_len = update_field_min_len.clone();
                                                        Callback::from(move |ev: InputEvent| {
                                                            let input: HtmlInputElement = ev.target_unchecked_into();
                                                            let val = input.value().parse::<usize>().ok();
                                                            update_field_min_len.emit((f_id, val));
                                                        })
                                                    };

                                                    let on_max_len_change = {
                                                        let update_field_max_len = update_field_max_len.clone();
                                                        Callback::from(move |ev: InputEvent| {
                                                            let input: HtmlInputElement = ev.target_unchecked_into();
                                                            let val = input.value().parse::<usize>().ok();
                                                            update_field_max_len.emit((f_id, val));
                                                        })
                                                    };

                                                    let on_validation_change = {
                                                        let update_field_validation = update_field_validation.clone();
                                                        Callback::from(move |ev: InputEvent| {
                                                            let input: HtmlInputElement = ev.target_unchecked_into();
                                                            update_field_validation.emit((f_id, input.value()));
                                                        })
                                                    };

                                                    let on_autogenerate_change = {
                                                        let update_field_autogenerate = update_field_autogenerate.clone();
                                                        Callback::from(move |ev: InputEvent| {
                                                            let input: HtmlInputElement = ev.target_unchecked_into();
                                                            update_field_autogenerate.emit((f_id, input.value()));
                                                        })
                                                    };

                                                    let on_min_val_change = {
                                                        let update_field_min_val = update_field_min_val.clone();
                                                        Callback::from(move |ev: InputEvent| {
                                                            let input: HtmlInputElement = ev.target_unchecked_into();
                                                            let val = input.value().parse::<f64>().ok();
                                                            update_field_min_val.emit((f_id, val));
                                                        })
                                                    };

                                                    let on_max_val_change = {
                                                        let update_field_max_val = update_field_max_val.clone();
                                                        Callback::from(move |ev: InputEvent| {
                                                            let input: HtmlInputElement = ev.target_unchecked_into();
                                                            let val = input.value().parse::<f64>().ok();
                                                            update_field_max_val.emit((f_id, val));
                                                        })
                                                    };

                                                    let on_help_text_change = {
                                                        let update_field_help_text = update_field_help_text.clone();
                                                        Callback::from(move |ev: InputEvent| {
                                                            let input: HtmlInputElement = ev.target_unchecked_into();
                                                            update_field_help_text.emit((f_id, input.value()));
                                                        })
                                                    };

                                                    let on_presentable_change = {
                                                        let update_field_presentable = update_field_presentable.clone();
                                                        let f_presentable = f.presentable;
                                                        Callback::from(move |_| {
                                                            update_field_presentable.emit((f_id, !f_presentable));
                                                        })
                                                    };

                                                    let on_hidden_change = {
                                                        let update_field_hidden = update_field_hidden.clone();
                                                        let f_hidden = f.hidden;
                                                        Callback::from(move |_| {
                                                            update_field_hidden.emit((f_id, !f_hidden));
                                                        })
                                                    };

                                                    let on_related_to_change = {
                                                        let update_field_related_to = update_field_related_to.clone();
                                                        Callback::from(move |ev: Event| {
                                                            let select: web_sys::HtmlSelectElement = ev.target_unchecked_into();
                                                            let val = select.value();
                                                            let val_opt = if val.is_empty() { None } else { Some(val) };
                                                            update_field_related_to.emit((f_id, val_opt));
                                                        })
                                                    };

                                                    let on_min_count_change = {
                                                        let update_field_min_count = update_field_min_count.clone();
                                                        Callback::from(move |ev: InputEvent| {
                                                            let input: HtmlInputElement = ev.target_unchecked_into();
                                                            let val = input.value().parse::<usize>().ok();
                                                            update_field_min_count.emit((f_id, val));
                                                        })
                                                    };

                                                    let on_max_count_change = {
                                                        let update_field_max_count = update_field_max_count.clone();
                                                        Callback::from(move |ev: InputEvent| {
                                                            let input: HtmlInputElement = ev.target_unchecked_into();
                                                            let val = input.value().parse::<usize>().ok();
                                                            update_field_max_count.emit((f_id, val));
                                                        })
                                                    };

                                                    let icon = match f_type.to_lowercase().as_str() {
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

                                                    let config_grid = match f_type.as_str() {
                                                        "Text" | "PlainText" => html! {
                                                            <div class="grid grid-cols-2 gap-4">
                                                                <div class="bg-surface-container-low p-3 rounded-lg industrial-border">
                                                                    <div class="flex items-center gap-1 mb-1">
                                                                        <span class="font-label-xs text-label-xs text-on-surface-variant uppercase">{"Min length"}</span>
                                                                        <span class="material-symbols-outlined text-[14px] text-on-surface-variant/60 hover:text-on-surface cursor-help transition-colors" title="Minimum character length allowed">{"info"}</span>
                                                                    </div>
                                                                    <input type="number" min="0" value={f.min_len.map(|v| v.to_string()).unwrap_or_default()} oninput={on_min_len_change} placeholder="No min limit" class="w-full bg-transparent border-none p-0 focus:ring-0 text-body-sm text-on-surface outline-none" />
                                                                </div>
                                                                <div class="bg-surface-container-low p-3 rounded-lg industrial-border">
                                                                    <div class="flex items-center gap-1 mb-1">
                                                                        <span class="font-label-xs text-label-xs text-on-surface-variant uppercase">{"Max length"}</span>
                                                                        <span class="material-symbols-outlined text-[14px] text-on-surface-variant/60 hover:text-on-surface cursor-help transition-colors" title="Maximum character length allowed">{"info"}</span>
                                                                    </div>
                                                                    <input type="number" min="0" value={f.max_len.map(|v| v.to_string()).unwrap_or_default()} oninput={on_max_len_change} placeholder="Default to max 5000 characters" class="w-full bg-transparent border-none p-0 focus:ring-0 text-body-sm text-on-surface outline-none" />
                                                                </div>
                                                                <div class="bg-surface-container-low p-3 rounded-lg industrial-border">
                                                                    <div class="flex items-center gap-1 mb-1">
                                                                        <span class="font-label-xs text-label-xs text-on-surface-variant uppercase">{"Validation pattern"}</span>
                                                                    </div>
                                                                    <input type="text" value={f.validation_pattern.clone()} oninput={on_validation_change} placeholder="Ex. ^[a-z0-9]+$" class="w-full bg-transparent border-none p-0 focus:ring-0 text-body-sm text-on-surface outline-none font-code-md text-code-md" />
                                                                </div>
                                                                <div class="bg-surface-container-low p-3 rounded-lg industrial-border">
                                                                    <div class="flex items-center gap-1 mb-1">
                                                                        <span class="font-label-xs text-label-xs text-on-surface-variant uppercase">{"Autogenerate pattern"}</span>
                                                                        <span class="material-symbols-outlined text-[14px] text-on-surface-variant/60 hover:text-on-surface cursor-help transition-colors" title="Pattern for generating random default values, e.g. [a-z0-9]{30}">{"info"}</span>
                                                                    </div>
                                                                    <input type="text" value={f.autogenerate_pattern.clone()} oninput={on_autogenerate_change} placeholder="Ex. [a-z0-9]{30}" class="w-full bg-transparent border-none p-0 focus:ring-0 text-body-sm text-on-surface outline-none font-code-md text-code-md" />
                                                                </div>
                                                            </div>
                                                        },
                                                        "Number" => html! {
                                                            <div class="grid grid-cols-2 gap-4">
                                                                <div class="bg-surface-container-low p-3 rounded-lg industrial-border">
                                                                    <div class="flex items-center gap-1 mb-1">
                                                                        <span class="font-label-xs text-label-xs text-on-surface-variant uppercase">{"Min value"}</span>
                                                                        <span class="material-symbols-outlined text-[14px] text-on-surface-variant/60 hover:text-on-surface cursor-help transition-colors" title="Minimum numerical value allowed">{"info"}</span>
                                                                    </div>
                                                                    <input type="number" step="any" value={f.min_val.map(|v| v.to_string()).unwrap_or_default()} oninput={on_min_val_change} placeholder="No min limit" class="w-full bg-transparent border-none p-0 focus:ring-0 text-body-sm text-on-surface outline-none" />
                                                                </div>
                                                                <div class="bg-surface-container-low p-3 rounded-lg industrial-border">
                                                                    <div class="flex items-center gap-1 mb-1">
                                                                        <span class="font-label-xs text-label-xs text-on-surface-variant uppercase">{"Max value"}</span>
                                                                        <span class="material-symbols-outlined text-[14px] text-on-surface-variant/60 hover:text-on-surface cursor-help transition-colors" title="Maximum numerical value allowed">{"info"}</span>
                                                                    </div>
                                                                    <input type="number" step="any" value={f.max_val.map(|v| v.to_string()).unwrap_or_default()} oninput={on_max_val_change} placeholder="No max limit" class="w-full bg-transparent border-none p-0 focus:ring-0 text-body-sm text-on-surface outline-none" />
                                                                </div>
                                                            </div>
                                                        },
                                                        "Relation" | "File" => {
                                                            let is_relation = f.data_type == "Relation";
                                                            let current_rel = f.related_to.clone().unwrap_or_default();
                                                            let count_help = if is_relation {
                                                                "Min/max records stored for this field. More than 1 stores an array (One-to-Many)."
                                                            } else {
                                                                "Min/max files stored for this field. More than 1 allows multiple uploads."
                                                            };
                                                            html! {
                                                                <div class="grid grid-cols-2 gap-4">
                                                                    if is_relation {
                                                                        <div class="bg-surface-container-low p-3 rounded-lg industrial-border col-span-2">
                                                                            <div class="flex items-center gap-1 mb-1">
                                                                                <span class="font-label-xs text-label-xs text-on-surface-variant uppercase">{"Related collection"}</span>
                                                                                <span class="material-symbols-outlined text-[14px] text-on-surface-variant/60">{"link"}</span>
                                                                            </div>
                                                                            <select value={current_rel.clone()} onchange={on_related_to_change} class="w-full bg-transparent border-none p-0 focus:ring-0 text-body-sm text-on-surface cursor-pointer focus:outline-none">
                                                                                <option value="" selected={current_rel.is_empty()}>{"Select collection..."}</option>
                                                                                {
                                                                                    available_collections.iter().map(|col| {
                                                                                        let is_selected = current_rel == col.name;
                                                                                        html! {
                                                                                            <option value={col.name.clone()} selected={is_selected}>{col.name.clone()}</option>
                                                                                        }
                                                                                    }).collect::<Html>()
                                                                                }
                                                                            </select>
                                                                        </div>
                                                                    }
                                                                    <div class="bg-surface-container-low p-3 rounded-lg industrial-border">
                                                                        <div class="flex items-center gap-1 mb-1">
                                                                            <span class="font-label-xs text-label-xs text-on-surface-variant uppercase">{"Min items"}</span>
                                                                            <span class="material-symbols-outlined text-[14px] text-on-surface-variant/60 hover:text-on-surface cursor-help transition-colors" title={count_help}>{"info"}</span>
                                                                        </div>
                                                                        <input type="number" min="0" value={f.min_count.map(|v| v.to_string()).unwrap_or_default()} oninput={on_min_count_change} placeholder="No min limit" class="w-full bg-transparent border-none p-0 focus:ring-0 text-body-sm text-on-surface outline-none" />
                                                                    </div>
                                                                    <div class="bg-surface-container-low p-3 rounded-lg industrial-border">
                                                                        <div class="flex items-center gap-1 mb-1">
                                                                            <span class="font-label-xs text-label-xs text-on-surface-variant uppercase">{"Max items"}</span>
                                                                            <span class="material-symbols-outlined text-[14px] text-on-surface-variant/60 hover:text-on-surface cursor-help transition-colors" title={count_help}>{"info"}</span>
                                                                        </div>
                                                                        <input type="number" min="1" value={f.max_count.map(|v| v.to_string()).unwrap_or_default()} oninput={on_max_count_change} placeholder="No max limit" class="w-full bg-transparent border-none p-0 focus:ring-0 text-body-sm text-on-surface outline-none" />
                                                                    </div>
                                                                    if !is_relation {
                                                                        <div class="bg-surface-container-low p-3 rounded-lg industrial-border col-span-2">
                                                                            <div class="flex items-center gap-1 mb-1">
                                                                                <span class="font-label-xs text-label-xs text-on-surface-variant uppercase">{"File name pattern"}</span>
                                                                                <span class="material-symbols-outlined text-[14px] text-on-surface-variant/60 hover:text-on-surface cursor-help transition-colors" title="Regex matched against the original file name, e.g. \\.(png|jpe?g)$ to restrict extensions">{"info"}</span>
                                                                            </div>
                                                                            <input type="text" value={f.validation_pattern.clone()} oninput={on_validation_change} placeholder="Ex. \\.(png|jpe?g)$" class="w-full bg-transparent border-none p-0 focus:ring-0 text-body-sm text-on-surface outline-none font-code-md text-code-md" />
                                                                        </div>
                                                                    }
                                                                </div>
                                                            }
                                                        },
                                                        _ => html! {}
                                                    };

                                                    let f_help_text = f.help_text.clone();
                                                    let f_presentable = f.presentable;
                                                    let f_hidden = f.hidden;

                                                    let config_panel = if f.expanded {
                                                        html! {
                                                            <div class="p-4 flex flex-col gap-4 bg-white border-t border-outline-variant">
                                                                {config_grid}

                                                                <div class="bg-surface-container-low p-3 rounded-lg industrial-border">
                                                                    <div class="flex items-center gap-1 mb-1">
                                                                        <span class="font-label-xs text-label-xs text-on-surface-variant uppercase">{"Help text"}</span>
                                                                    </div>
                                                                    <input type="text" value={f_help_text} oninput={on_help_text_change} placeholder="Help text" class="w-full bg-transparent border-none p-0 focus:ring-0 text-body-sm text-on-surface outline-none" />
                                                                </div>

                                                                <div class="flex items-center justify-between">
                                                                    <div class="flex items-center gap-6">
                                                                        <label class="flex items-center gap-2 cursor-pointer">
                                                                            <input type="checkbox" checked={f_req} onchange={on_req_change} class="rounded-sm border-outline-variant text-primary focus:ring-primary" />
                                                                            <span class="text-body-sm text-on-surface">{"Required (!='')"}</span>
                                                                            <span class="relative group/tooltip inline-flex items-center" onclick={Callback::from(|e: MouseEvent| e.stop_propagation())}>
                                                                                <span class="material-symbols-outlined text-[14px] text-on-surface-variant/60 hover:text-on-surface cursor-help transition-colors" title="Requires field to have a non-empty value">{"info"}</span>
                                                                                <span class="opacity-0 pointer-events-none group-hover/tooltip:opacity-100 transition-opacity duration-150 absolute bottom-full mb-1.5 left-0 w-44 bg-inverse-surface text-inverse-on-surface text-[11px] leading-snug font-normal px-2.5 py-1.5 rounded shadow-xl z-50 border border-outline/20 whitespace-normal text-left">
                                                                                    {"Requires field to have a non-empty value"}
                                                                                    <span class="absolute top-full left-2 border-4 border-transparent border-t-inverse-surface"></span>
                                                                                </span>
                                                                            </span>
                                                                        </label>
                                                                        <label class="flex items-center gap-2 cursor-pointer relative">
                                                                            <input type="checkbox" checked={f_presentable} onchange={on_presentable_change} class="rounded-sm border-outline-variant text-primary focus:ring-primary" />
                                                                            <span class="text-body-sm text-on-surface">{"Presentable"}</span>
                                                                            <span class="relative group/tooltip inline-flex items-center" onclick={Callback::from(|e: MouseEvent| e.stop_propagation())}>
                                                                                <span class="material-symbols-outlined text-[14px] text-on-surface-variant/60 hover:text-on-surface cursor-help transition-colors" title="Used as display label in relation pickers">{"info"}</span>
                                                                                <span class="opacity-0 pointer-events-none group-hover/tooltip:opacity-100 transition-opacity duration-150 absolute bottom-full mb-1.5 left-1/2 -translate-x-1/2 w-48 bg-inverse-surface text-inverse-on-surface text-[11px] leading-snug font-normal px-2.5 py-1.5 rounded shadow-xl z-50 border border-outline/20 whitespace-normal text-center">
                                                                                    {"Used as display label in relation pickers"}
                                                                                    <span class="absolute top-full left-1/2 -translate-x-1/2 border-4 border-transparent border-t-inverse-surface"></span>
                                                                                </span>
                                                                            </span>
                                                                        </label>
                                                                        <label class="flex items-center gap-2 cursor-pointer">
                                                                            <input type="checkbox" checked={f_hidden} onchange={on_hidden_change} class="rounded-sm border-outline-variant text-primary focus:ring-primary" />
                                                                            <span class="text-body-sm text-on-surface">{"Hidden"}</span>
                                                                            <span class="relative group/tooltip inline-flex items-center" onclick={Callback::from(|e: MouseEvent| e.stop_propagation())}>
                                                                                <span class="material-symbols-outlined text-[14px] text-on-surface-variant/60 hover:text-on-surface cursor-help transition-colors" title="Hides field from public API responses">{"info"}</span>
                                                                                <span class="opacity-0 pointer-events-none group-hover/tooltip:opacity-100 transition-opacity duration-150 absolute bottom-full mb-1.5 right-0 w-44 bg-inverse-surface text-inverse-on-surface text-[11px] leading-snug font-normal px-2.5 py-1.5 rounded shadow-xl z-50 border border-outline/20 whitespace-normal text-left">
                                                                                    {"Hides field from public API responses"}
                                                                                    <span class="absolute top-full right-2 border-4 border-transparent border-t-inverse-surface"></span>
                                                                                </span>
                                                                            </span>
                                                                        </label>
                                                                    </div>
                                                                </div>
                                                            </div>
                                                        }
                                                    } else {
                                                        html! {}
                                                    };

                                                    if f.expanded {
                                                        html! {
                                                            <div class="bg-surface-container-low rounded industrial-border overflow-hidden" key={f_id}>
                                                                <div class="flex items-center gap-4 p-3 border-b border-outline-variant bg-surface-container-highest/30">
                                                                    <span class="material-symbols-outlined text-on-surface-variant">{icon}</span>
                                                                    <input type="text" value={f_name} oninput={on_name_change} placeholder="field_name" class="flex-1 min-w-0 bg-transparent border-b border-dashed border-outline-variant hover:border-outline focus:border-primary focus:outline-none py-0.5 font-code-md text-code-md text-on-surface" />

                                                                    <div class="flex items-center gap-3">
                                                                        <select value={f_type.clone()} onchange={on_type_change} class="bg-surface-container-low border border-outline-variant px-2 py-1 rounded text-[11px] font-bold text-on-surface cursor-pointer focus:outline-none">
                                                                            <option value="PlainText" selected={f_type == "PlainText" || f_type == "Text"}>{"PlainText"}</option>
                                                                            <option value="RichText" selected={f_type == "RichText" || f_type == "Richtext" || f_type == "Editor"}>{"RichText"}</option>
                                                                            <option value="Number" selected={f_type == "Number"}>{"Number"}</option>
                                                                            <option value="Bool" selected={f_type == "Bool"}>{"Bool"}</option>
                                                                            <option value="Email" selected={f_type == "Email"}>{"Email"}</option>
                                                                            <option value="Url" selected={f_type == "Url"}>{"Url"}</option>
                                                                            <option value="Date" selected={f_type == "Date"}>{"Date"}</option>
                                                                            <option value="Datetime" selected={f_type == "Datetime"}>{"Datetime"}</option>
                                                                            <option value="AutoDatetime" selected={f_type == "AutoDatetime" || f_type == "Autodate"}>{"AutoDatetime"}</option>
                                                                            <option value="File" selected={f_type == "File"}>{"File"}</option>
                                                                            <option value="Relation" selected={f_type == "Relation"}>{"Relation"}</option>
                                                                            <option value="Select" selected={f_type == "Select"}>{"Select"}</option>
                                                                            <option value="Json" selected={f_type == "Json"}>{"JSON"}</option>
                                                                            <option value="GeoPoint" selected={f_type == "GeoPoint"}>{"GeoPoint"}</option>
                                                                        </select>
                                                                        {if f_type == "Relation" {
                                                                            if f_multi {
                                                                                html! { <span class="px-1.5 py-0.5 bg-primary/10 text-primary border border-primary/20 rounded text-[9px] font-bold tracking-tight" title="One-to-Many relation">{"1:N"}</span> }
                                                                            } else {
                                                                                html! { <span class="px-1.5 py-0.5 bg-surface-container text-on-surface-variant border border-outline-variant/40 rounded text-[9px] font-medium tracking-tight" title="Single relation">{"1:1"}</span> }
                                                                            }
                                                                        } else {
                                                                            html! {}
                                                                        }}

                                                                        <button onclick={on_req_toggle} class={classes!("px-2", "py-1", "border", "rounded", "text-[10px]", "font-bold", "transition-colors", if f_req { "bg-primary-container/20 border-primary text-primary" } else { "bg-transparent border-outline-variant text-on-surface-variant hover:border-outline" })}>
                                                                            {"REQ"}
                                                                        </button>

                                                                        <button onclick={on_toggle_expand} class="text-primary transition-colors p-1">
                                                                            <span class="material-symbols-outlined text-[18px]">{"settings"}</span>
                                                                        </button>

                                                                        <button onclick={on_remove} class="text-on-surface-variant hover:text-error transition-colors p-1">
                                                                            <span class="material-symbols-outlined text-[18px]">{"delete"}</span>
                                                                        </button>
                                                                    </div>
                                                                </div>
                                                                {config_panel}
                                                            </div>
                                                        }
                                                    } else {
                                                        html! {
                                                            <div class="flex items-center gap-3 bg-white p-3 rounded industrial-border hover:border-outline transition-colors" key={f_id}>
                                                                <span class="material-symbols-outlined text-on-surface-variant">{icon}</span>
                                                                <input type="text" value={f_name} oninput={on_name_change} placeholder="field_name" class="flex-1 min-w-0 bg-transparent border-b border-dashed border-outline-variant hover:border-outline focus:border-primary focus:outline-none py-0.5 font-code-md text-code-md text-on-surface" />

                                                                <div class="flex items-center gap-3">
                                                                    <select value={f_type.clone()} onchange={on_type_change} class="bg-surface-container-low border border-outline-variant px-2 py-1 rounded text-[11px] font-bold text-on-surface cursor-pointer focus:outline-none">
                                                                        <option value="PlainText" selected={f_type == "PlainText" || f_type == "Text"}>{"PlainText"}</option>
                                                                        <option value="RichText" selected={f_type == "RichText" || f_type == "Richtext" || f_type == "Editor"}>{"RichText"}</option>
                                                                        <option value="Number" selected={f_type == "Number"}>{"Number"}</option>
                                                                        <option value="Bool" selected={f_type == "Bool"}>{"Bool"}</option>
                                                                        <option value="Email" selected={f_type == "Email"}>{"Email"}</option>
                                                                        <option value="Url" selected={f_type == "Url"}>{"Url"}</option>
                                                                        <option value="Date" selected={f_type == "Date"}>{"Date"}</option>
                                                                        <option value="Datetime" selected={f_type == "Datetime"}>{"Datetime"}</option>
                                                                        <option value="AutoDatetime" selected={f_type == "AutoDatetime" || f_type == "Autodate"}>{"AutoDatetime"}</option>
                                                                        <option value="File" selected={f_type == "File"}>{"File"}</option>
                                                                        <option value="Relation" selected={f_type == "Relation"}>{"Relation"}</option>
                                                                        <option value="Select" selected={f_type == "Select"}>{"Select"}</option>
                                                                        <option value="Json" selected={f_type == "Json"}>{"JSON"}</option>
                                                                        <option value="GeoPoint" selected={f_type == "GeoPoint"}>{"GeoPoint"}</option>
                                                                    </select>
                                                                    {if f_type == "Relation" {
                                                                        if f_multi {
                                                                            html! { <span class="px-1.5 py-0.5 bg-primary/10 text-primary border border-primary/20 rounded text-[9px] font-bold tracking-tight" title="One-to-Many relation">{"1:N"}</span> }
                                                                        } else {
                                                                            html! { <span class="px-1.5 py-0.5 bg-surface-container text-on-surface-variant border border-outline-variant/40 rounded text-[9px] font-medium tracking-tight" title="Single relation">{"1:1"}</span> }
                                                                        }
                                                                    } else {
                                                                        html! {}
                                                                    }}

                                                                    <button onclick={on_req_toggle} class={classes!("px-2", "py-1", "border", "rounded", "text-[10px]", "font-bold", "transition-colors", if f_req { "bg-primary-container/20 border-primary text-primary" } else { "bg-transparent border-outline-variant text-on-surface-variant hover:border-outline" })}>
                                                                        {"REQ"}
                                                                    </button>

                                                                    <button onclick={on_toggle_expand} class="text-on-surface-variant hover:text-primary transition-colors p-1">
                                                                        <span class="material-symbols-outlined text-[18px]">{"settings"}</span>
                                                                    </button>

                                                                    <button onclick={on_remove} class="text-on-surface-variant hover:text-error transition-colors p-1">
                                                                        <span class="material-symbols-outlined text-[18px]">{"delete"}</span>
                                                                    </button>
                                                                </div>
                                                            </div>
                                                        }
                                                    }
                                                }).collect::<Html>()
                                            }
                                        </div>

                                        <button onclick={add_field} class="mt-4 w-full py-3 border border-dashed border-outline-variant hover:border-primary hover:text-primary rounded-lg text-body-sm font-body-sm flex items-center justify-center gap-2 transition-all group">
                                            <span class="material-symbols-outlined text-on-surface-variant group-hover:text-primary">{"add"}</span>
                                            {"New field"}
                                        </button>
                                    </>
                                }
                            } else if *active_tab == "rules" {
                                let rules = vec![
                                    (
                                        "List / Search Rule",
                                        list_rule.clone(),
                                        list_expr.clone(),
                                        "Anyone can search and list the records of this collection.",
                                    ),
                                    (
                                        "View Rule",
                                        view_rule.clone(),
                                        view_expr.clone(),
                                        "Anyone can view individual record detail.",
                                    ),
                                    (
                                        "Create Rule",
                                        create_rule.clone(),
                                        create_expr.clone(),
                                        "Restricted to administrators by default.",
                                    ),
                                    (
                                        "Update Rule",
                                        update_rule.clone(),
                                        update_expr.clone(),
                                        "Restricted to administrators by default.",
                                    ),
                                    (
                                        "Delete Rule",
                                        delete_rule.clone(),
                                        delete_expr.clone(),
                                        "Restricted to administrators by default.",
                                    ),
                                ];

                                html! {
                                    <div class="mt-6 flex flex-col gap-6">
                                        {
                                            rules.into_iter().map(|(title, rule_type, rule_expr, desc)| {
                                                let r_type = rule_type.clone();
                                                let r_expr = rule_expr.clone();

                                                let select_rule_type = {
                                                    let rule_type = rule_type.clone();
                                                    Callback::from(move |ev: Event| {
                                                        let select: web_sys::HtmlSelectElement = ev.target_unchecked_into();
                                                        rule_type.set(select.value());
                                                    })
                                                };

                                                let update_expr_val = {
                                                    let rule_expr = rule_expr.clone();
                                                    Callback::from(move |ev: InputEvent| {
                                                        let input: HtmlInputElement = ev.target_unchecked_into();
                                                        rule_expr.set(input.value());
                                                    })
                                                };

                                                html! {
                                                    <div class="bg-white p-4 rounded industrial-border flex flex-col gap-3" key={title}>
                                                        <div class="flex justify-between items-center">
                                                            <div>
                                                                <h4 class="font-bold text-xs text-on-surface uppercase tracking-wider">{title}</h4>
                                                                <p class="text-[11px] text-on-surface-variant/75">{desc}</p>
                                                            </div>
                                                            <select value={(*r_type).clone()} onchange={select_rule_type} class="bg-surface-container-low border border-outline-variant px-3 py-1 rounded text-xs font-bold text-on-surface cursor-pointer focus:outline-none">
                                                                <option value="public" selected={*r_type == "public"}>{"Everyone (public)"}</option>
                                                                <option value="admin" selected={*r_type == "admin"}>{"Admin only"}</option>
                                                                <option value="custom" selected={*r_type == "custom"}>{"Custom rule"}</option>
                                                            </select>
                                                        </div>

                                                        {
                                                            if *r_type == "custom" {
                                                                html! {
                                                                    <div class="flex flex-col gap-1">
                                                                        <input type="text" value={(*r_expr).clone()} oninput={update_expr_val} placeholder="@request.auth.id != ''" class="w-full bg-surface-container-low border border-outline-variant rounded px-3 py-2 font-code-md text-code-md text-on-surface focus:ring-primary focus:border-primary outline-none" />
                                                                        <span class="text-[10px] text-on-surface-variant/60">{"Use standard filters. E.g. @request.auth.id = id or @request.auth.role = 'editor'"}</span>
                                                                    </div>
                                                                }
                                                            } else {
                                                                html! {}
                                                            }
                                                        }
                                                    </div>
                                                }
                                            }).collect::<Html>()
                                        }
                                    </div>
                                }
                            } else {
                                html! {}
                            }
                        }
                    </div>
                </div>

                <footer class="px-6 py-4 border-t border-outline-variant flex justify-end gap-3 bg-surface-container-lowest">
                    <button onclick={on_close_click} class="px-4 py-2 border border-outline-variant rounded-lg text-body-sm font-bold text-on-surface hover:bg-surface-container-high transition-colors">
                        {"Cancel"}
                    </button>
                    <button onclick={on_submit} class="px-4 py-2 bg-primary hover:bg-primary-container text-on-primary rounded-lg text-body-sm font-bold shadow-sm transition-all active:scale-95">
                        {"Save changes"}
                    </button>
                </footer>
            </section>
        </div>
    }
}
