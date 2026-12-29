use crate::components::data_table::column::{
    ColumnDef, bool_render, clipped_text_render, date_render, default_render, file_render,
    geopoint_render, id_render, json_render, relation_render, richtext_render,
};
use crate::models::collection::Collection;

pub fn columns_from_schema(schema: &Collection) -> Vec<ColumnDef> {
    let mut cols = Vec::new();

    // Add "id" column first
    cols.push(
        ColumnDef::new("id", "id")
            .data_type("id")
            .render(id_render)
            .icon("key")
            .sortable(),
    );

    // Add dynamically each field of the collection
    for field in &schema.fields {
        if matches!(field.name.as_str(), "id" | "created" | "updated") {
            continue;
        }

        let key = field.name.clone();
        let header = field.name.clone();
        let data_type = field.data_type.clone();
        let is_multiple = field.is_multiple();

        // Choose icon depending on data type
        let icon = match data_type.to_lowercase().as_str() {
            "email" => Some("mail"),
            "url" => Some("link"),
            "bool" => Some("check_box"),
            "number" => Some("123"),
            "relation" => {
                if is_multiple {
                    Some("library_add")
                } else {
                    Some("link")
                }
            }
            "datetime" | "autodatetime" | "autodate" => Some("schedule"),
            "date" => Some("calendar_today"),
            "file" => Some("attach_file"),
            "select" => Some("list"),
            "geopoint" => Some("location_on"),
            "json" => Some("data_object"),
            "richtext" | "editor" => Some("article"),
            _ => Some("text_fields"),
        };

        let key_clone = key.clone();
        let dt_clone = data_type.clone();
        let col_name = schema.name.clone();

        let mut col_def =
            ColumnDef::new(&key, &header)
                .data_type(&data_type)
                .render(
                    move |cell_val, on_view| match dt_clone.to_lowercase().as_str() {
                        "bool" => bool_render(cell_val, on_view),
                        "number" => default_render(cell_val, on_view),
                        "relation" => relation_render(cell_val, is_multiple, on_view),
                        "datetime" | "autodatetime" | "autodate" => date_render(cell_val, on_view),
                        "date" => date_render(cell_val, on_view),
                        "geopoint" => geopoint_render(cell_val, on_view),
                        "file" => {
                            file_render(col_name.clone(), key_clone.clone(), cell_val, on_view)
                        }
                        "json" => json_render(key_clone.clone(), cell_val, on_view),
                        "richtext" | "editor" => {
                            richtext_render(key_clone.clone(), cell_val, on_view)
                        }
                        _ => clipped_text_render(
                            key_clone.clone(),
                            dt_clone.clone(),
                            cell_val,
                            on_view,
                        ),
                    },
                );

        if let Some(ic) = icon {
            col_def = col_def.icon(ic);
        }
        col_def = col_def.sortable();
        cols.push(col_def);
    }

    // Add "created" column
    cols.push(
        ColumnDef::new("created", "created")
            .data_type("datetime")
            .render(date_render)
            .icon("schedule")
            .sortable(),
    );

    // Add "updated" column
    cols.push(
        ColumnDef::new("updated", "updated")
            .data_type("datetime")
            .render(date_render)
            .icon("update")
            .sortable(),
    );

    cols
}
