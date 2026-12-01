use std::collections::HashMap;

use yew::prelude::*;

use crate::{
    api::client::ApiClient,
    components::relation_picker_modal::extract_record_title,
    models::collection::{Collection, Field},
};

/// Splits a raw relation field value into the selected record ids.
pub fn relation_ids(raw: &str, multiple: bool) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "[]" {
        return Vec::new();
    }
    if !multiple {
        return vec![trimmed.to_string()];
    }
    if let Ok(ids) = serde_json::from_str::<Vec<String>>(trimmed) {
        return ids
            .into_iter()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
            .collect();
    }
    trimmed
        .split(',')
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect()
}

/// Collects `(target_collection, record_id)` pairs for every selected relation
/// so a single hook call can resolve all labels at once.
pub fn relation_lookup_pairs(
    collection_fields: &[Field],
    fields: &HashMap<String, String>,
) -> Vec<(String, String)> {
    collection_fields
        .iter()
        .filter(|f| f.data_type.eq_ignore_ascii_case("relation"))
        .flat_map(|f| {
            let target = f.related_to.clone().unwrap_or_default();
            let raw = fields.get(&f.name).cloned().unwrap_or_default();
            relation_ids(&raw, f.is_multiple())
                .into_iter()
                .map(move |id| (target.clone(), id))
        })
        .collect()
}

/// Resolves related record ids to the same human-readable titles the relation
/// picker uses (presentable fields, then a type-priority fallback). Unresolved
/// ids are simply absent, so callers can fall back to showing the UUID.
#[hook]
pub fn use_relation_labels(pairs: Vec<(String, String)>) -> HashMap<String, String> {
    let labels = use_state(HashMap::<String, String>::new);

    {
        let labels = labels.clone();
        use_effect_with(pairs, move |pairs| {
            let pairs = pairs.clone();
            wasm_bindgen_futures::spawn_local(async move {
                if pairs.is_empty() {
                    return;
                }

                let client = ApiClient::default();
                let mut schemas = HashMap::<String, Option<Collection>>::new();
                let mut resolved = HashMap::<String, String>::new();

                for (target, id) in pairs {
                    if target.trim().is_empty() || id.trim().is_empty() {
                        continue;
                    }
                    if !schemas.contains_key(&target) {
                        let schema = client.get_collection_by_name(&target).await.ok();
                        schemas.insert(target.clone(), schema);
                    }
                    let schema = schemas.get(&target).and_then(|s| s.as_ref());
                    if let Ok(record) = client.get_record(&target, &id).await {
                        if let Some(title) = extract_record_title(&record, schema) {
                            resolved.insert(id, title);
                        }
                    }
                }

                if !resolved.is_empty() {
                    let mut merged = (*labels).clone();
                    merged.extend(resolved);
                    labels.set(merged);
                }
            });

            || ()
        });
    }

    (*labels).clone()
}
