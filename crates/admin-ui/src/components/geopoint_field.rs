use web_sys::HtmlInputElement;
use yew::prelude::*;

use crate::models::geopoint;

#[derive(Properties, PartialEq)]
pub struct GeoPointFieldProps {
    pub label: String,
    /// Stored value as `"latitude,longitude"` or empty.
    pub value: String,
    pub on_change: Callback<String>,
    #[prop_or_default]
    pub required: bool,
}

#[function_component(GeoPointField)]
pub fn geopoint_field(props: &GeoPointFieldProps) -> Html {
    let (lat_part, lng_part) = geopoint::split_parts(&props.value);
    let error = geopoint::validation_error(&props.value);

    let on_lat_input = {
        let on_change = props.on_change.clone();
        let lng = lng_part.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_unchecked_into();
            on_change.emit(geopoint::join_parts(&input.value(), &lng));
        })
    };

    let on_lng_input = {
        let on_change = props.on_change.clone();
        let lat = lat_part.clone();
        Callback::from(move |e: InputEvent| {
            let input: HtmlInputElement = e.target_unchecked_into();
            on_change.emit(geopoint::join_parts(&lat, &input.value()));
        })
    };

    let input_class = if error.is_some() {
        "w-full bg-white border border-error rounded p-3 font-code-md text-code-md text-on-surface focus:outline-none"
    } else {
        "w-full bg-white border border-outline-variant rounded p-3 font-code-md text-code-md text-on-surface focus:border-primary focus:outline-none"
    };

    html! {
        <div class="group">
            <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                <span class="material-symbols-outlined text-[14px]">{"location_on"}</span>
                { &props.label }
                if props.required {
                    <span class="text-error font-bold ml-0.5">{"*"}</span>
                }
            </label>
            <div class="grid grid-cols-2 gap-2">
                <div>
                    <span class="block text-[10px] uppercase tracking-wide text-on-surface-variant/70 mb-1">
                        {"Latitude"}
                    </span>
                    <input
                        type="text"
                        inputmode="decimal"
                        autocomplete="off"
                        placeholder="37.7749"
                        value={lat_part}
                        oninput={on_lat_input}
                        class={input_class}
                    />
                </div>
                <div>
                    <span class="block text-[10px] uppercase tracking-wide text-on-surface-variant/70 mb-1">
                        {"Longitude"}
                    </span>
                    <input
                        type="text"
                        inputmode="decimal"
                        autocomplete="off"
                        placeholder="-122.4194"
                        value={lng_part}
                        oninput={on_lng_input}
                        class={input_class}
                    />
                </div>
            </div>
            if let Some(err) = error {
                <p class="mt-1 flex items-center gap-1 text-[11px] text-error font-medium">
                    <span class="material-symbols-outlined text-[13px]">{"error"}</span>
                    { err }
                </p>
            } else {
                <p class="mt-1 text-[10px] text-on-surface-variant/70">
                    {"Decimal degrees · latitude -90..90, longitude -180..180"}
                </p>
            }
        </div>
    }
}
