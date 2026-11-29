use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use web_sys::HtmlInputElement;
use yew::prelude::*;

#[wasm_bindgen]
extern "C" {
    type FlatpickrInstance;

    #[wasm_bindgen(js_name = flatpickr)]
    fn create_picker(element: &HtmlInputElement, options: &JsValue) -> FlatpickrInstance;

    #[wasm_bindgen(method, js_name = setDate)]
    fn set_date(this: &FlatpickrInstance, date: &JsValue, trigger_change: bool);

    #[wasm_bindgen(method)]
    fn clear(this: &FlatpickrInstance, trigger_change: bool);

    #[wasm_bindgen(method)]
    fn destroy(this: &FlatpickrInstance);
}

struct PickerHandle {
    instance: FlatpickrInstance,
    _on_change: Closure<dyn FnMut(JsValue, String, JsValue)>,
}

#[derive(Properties, PartialEq)]
pub struct DateTimeFieldProps {
    pub label: String,
    /// Stored timestamp (RFC 3339, legacy `YYYY-MM-DD HH:MM:SS`, or a date).
    pub value: String,
    pub on_change: Callback<String>,
    #[prop_or_default]
    pub required: bool,
    /// Render a date-only picker (`YYYY-MM-DD`) instead of a date-time picker.
    #[prop_or_default]
    pub date_only: bool,
}

#[function_component(DateTimeField)]
pub fn datetime_field(props: &DateTimeFieldProps) -> Html {
    let input_ref = use_node_ref();
    let handle: Rc<RefCell<Option<PickerHandle>>> = use_mut_ref(|| None);
    let last_value = use_mut_ref(|| props.value.clone());

    {
        let input_ref = input_ref.clone();
        let handle_for_effect = handle.clone();
        let handle_for_cleanup = handle.clone();
        let last_value = last_value.clone();
        let on_change = props.on_change.clone();
        let initial = props.value.clone();
        let date_only = props.date_only;

        use_effect_with((), move |_| {
            if let Some(input) = input_ref.cast::<HtmlInputElement>() {
                let on_change_closure = Closure::<dyn FnMut(JsValue, String, JsValue)>::new(
                    move |dates: JsValue, _date_str: String, _instance: JsValue| {
                        let value = iso_value_from_dates(&dates, date_only);
                        *last_value.borrow_mut() = value.clone();
                        on_change.emit(value);
                    },
                );

                let options = build_options(&initial, on_change_closure.as_ref(), date_only);
                let instance = create_picker(&input, &options);

                *handle_for_effect.borrow_mut() = Some(PickerHandle {
                    instance,
                    _on_change: on_change_closure,
                });
            }

            move || {
                if let Some(handle) = handle_for_cleanup.borrow_mut().take() {
                    handle.instance.destroy();
                }
            }
        });
    }

    {
        let handle = handle.clone();
        let last_value = last_value.clone();
        let value = props.value.clone();
        let date_only = props.date_only;

        use_effect_with(value, move |value| {
            if *last_value.borrow() != *value {
                if let Some(handle) = handle.borrow().as_ref() {
                    sync_value(handle, value, date_only);
                }
                *last_value.borrow_mut() = value.clone();
            }
            || ()
        });
    }

    let has_value = !props.value.trim().is_empty();
    let icon = if props.date_only {
        "calendar_today"
    } else {
        "schedule"
    };
    let placeholder = if props.date_only {
        "Select date..."
    } else {
        "Select date & time..."
    };
    let input_title = if props.date_only {
        "Local date"
    } else {
        "Local date and time"
    };
    let clear_title = if props.date_only {
        "Clear date"
    } else {
        "Clear date and time"
    };

    let on_clear = {
        let handle = handle.clone();
        let last_value = last_value.clone();
        let on_change = props.on_change.clone();
        Callback::from(move |_| {
            if let Some(handle) = handle.borrow().as_ref() {
                handle.instance.clear(false);
            }
            *last_value.borrow_mut() = String::new();
            on_change.emit(String::new());
        })
    };

    html! {
        <div class="group relative w-full">
            <label class="block font-label-xs text-label-xs text-on-surface-variant mb-1 flex items-center gap-1">
                <span class="material-symbols-outlined text-[14px]">{icon}</span>
                {props.label.clone()}
                {if props.required {
                    html! { <span class="text-error font-bold ml-0.5">{"*"}</span> }
                } else {
                    html! {}
                }}
            </label>

            <div class="relative">
                <input
                    ref={input_ref}
                    type="text"
                    readonly=true
                    autocomplete="off"
                    title={input_title}
                    placeholder={placeholder}
                    aria-label={props.label.clone()}
                    class="w-full bg-surface-container-lowest border border-outline-variant rounded p-3 pr-16 font-body-sm text-body-sm text-on-surface placeholder:text-on-surface-variant/50 outline-none cursor-pointer transition-colors hover:border-outline focus:border-primary focus:ring-2 focus:ring-primary/10"
                />

                {if has_value {
                    html! {
                        <button
                            type="button"
                            onclick={on_clear}
                            title={clear_title}
                            class="absolute right-9 top-1/2 -translate-y-1/2 text-on-surface-variant/60 hover:text-error hover:bg-surface-container-high rounded p-1 transition-colors"
                        >
                            <span class="material-symbols-outlined text-[16px]">{"close"}</span>
                        </button>
                    }
                } else {
                    html! {}
                }}

                <span class="material-symbols-outlined absolute right-3 top-1/2 -translate-y-1/2 text-[18px] text-primary pointer-events-none">
                    {"calendar_month"}
                </span>
            </div>
        </div>
    }
}

fn build_options(initial: &str, on_change: &JsValue, date_only: bool) -> JsValue {
    let options = js_sys::Object::new();

    if date_only {
        set_option(&options, "enableTime", JsValue::FALSE);
    } else {
        set_option(&options, "enableTime", JsValue::TRUE);
        set_option(&options, "time_24hr", JsValue::TRUE);
        set_option(&options, "enableSeconds", JsValue::TRUE);
        set_option(&options, "minuteIncrement", JsValue::from_f64(1.0));
    }

    set_option(
        &options,
        "dateFormat",
        JsValue::from_str(if date_only {
            "M j, Y"
        } else {
            "M j, Y · H:i:S"
        }),
    );
    set_option(&options, "allowInput", JsValue::FALSE);
    set_option(&options, "disableMobile", JsValue::TRUE);
    set_option(&options, "monthSelectorType", JsValue::from_str("static"));
    set_option(&options, "onChange", on_change.clone());
    set_option(
        &options,
        "prevArrow",
        JsValue::from_str(
            "<span class=\"material-symbols-outlined text-[18px]\">chevron_left</span>",
        ),
    );
    set_option(
        &options,
        "nextArrow",
        JsValue::from_str(
            "<span class=\"material-symbols-outlined text-[18px]\">chevron_right</span>",
        ),
    );

    if let Some(date) = parse_js_date(initial, date_only) {
        set_option(&options, "defaultDate", JsValue::from(date));
    }

    options.into()
}

fn set_option(options: &js_sys::Object, key: &str, value: JsValue) {
    let _ = js_sys::Reflect::set(options, &JsValue::from_str(key), &value);
}

fn parse_js_date(value: &str, date_only: bool) -> Option<js_sys::Date> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }

    if date_only {
        return parse_date_only(value);
    }

    let millis = js_sys::Date::parse(value);
    if millis.is_nan() {
        None
    } else {
        Some(js_sys::Date::new(&JsValue::from_f64(millis)))
    }
}

/// Build a local-midnight JS date from `YYYY-MM-DD`, avoiding the UTC
/// interpretation that `Date.parse("YYYY-MM-DD")` would apply.
fn parse_date_only(value: &str) -> Option<js_sys::Date> {
    let date_part = value.split(['T', ' ']).next().unwrap_or(value);
    let mut parts = date_part.split('-');

    let year = parts.next()?.parse::<u32>().ok()?;
    let month = parts.next()?.parse::<u32>().ok()?;
    let day = parts.next()?.parse::<u32>().ok()?;

    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let date = js_sys::Date::new_with_year_month_day(year, month as i32 - 1, day as i32);
    if date.get_full_year() == year && date.get_month() == month - 1 && date.get_date() == day {
        Some(date)
    } else {
        None
    }
}

fn sync_value(handle: &PickerHandle, value: &str, date_only: bool) {
    match parse_js_date(value, date_only) {
        Some(date) => handle.instance.set_date(&JsValue::from(date), false),
        None => handle.instance.clear(false),
    }
}

fn iso_value_from_dates(dates: &JsValue, date_only: bool) -> String {
    let dates = js_sys::Array::from(dates);
    if dates.length() == 0 {
        return String::new();
    }

    let date = js_sys::Date::new(&dates.get(0));

    if date_only {
        return format!(
            "{:04}-{:02}-{:02}",
            date.get_full_year(),
            date.get_month() + 1,
            date.get_date()
        );
    }

    let iso = date.to_iso_string();
    let iso = iso.as_string().unwrap_or_default();

    // The API stores second precision; drop the `.000` milliseconds.
    match iso.find('.') {
        Some(dot) if iso.ends_with('Z') => format!("{}Z", &iso[..dot]),
        _ => iso,
    }
}
