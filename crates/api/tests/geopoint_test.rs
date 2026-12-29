//! GeoPoint storage, validation, filtering and sorting behavior.
//!
//! GeoPoints are stored as canonical `"latitude,longitude"` TEXT. These tests
//! lock down normalization, bounds validation and numeric ordering/filtering
//! without requiring PostGIS.

mod common;

use axum::http::StatusCode;
use common::{
    TestApp, body_json, create_collection, create_record_api, expect, insert_superuser, login,
};
use serde_json::json;

async fn setup() -> (TestApp, String) {
    let app = TestApp::new("geopoint").await;
    insert_superuser(&app.db.pool, "admin@test.com", "admin_pw").await;
    let token = login(&app, "_superusers", "admin@test.com", "admin_pw").await;
    (app, token)
}

#[tokio::test]
async fn test_geopoint_validation_and_normalization() {
    let (app, token) = setup().await;

    create_collection(
        &app,
        "places",
        vec![
            json!({ "name": "name", "type": "text" }),
            json!({ "name": "location", "type": "geopoint" }),
        ],
        &token,
    )
    .await;

    create_collection(
        &app,
        "strict_places",
        vec![
            json!({ "name": "name", "type": "text" }),
            json!({ "name": "location", "type": "geopoint", "required": true }),
        ],
        &token,
    )
    .await;

    // Whitespace and alternate numeric formatting are canonicalised.
    let created = create_record_api(
        &app,
        "places",
        json!({ "name": "SF", "location": " 37.0 , -122.50 " }),
    )
    .await;
    let id = created["id"].as_str().expect("record id").to_string();
    assert_eq!(created["data"]["location"], "37,-122.5");

    let fetched = expect(
        app.get(&format!("/api/collections/places/records/{id}"))
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(fetched["data"]["location"], "37,-122.5");

    // Boundary coordinates are valid.
    for (name, value, canonical) in [
        ("north_pole", "90,180", "90,180"),
        ("south_pole", "-90,-180", "-90,-180"),
        ("origin", "-0,0", "0,0"),
    ] {
        let rec =
            create_record_api(&app, "places", json!({ "name": name, "location": value })).await;
        assert_eq!(rec["data"]["location"], canonical);
    }

    // Optional blank strings mean "not set".
    let blank = create_record_api(
        &app,
        "places",
        json!({ "name": "Nowhere", "location": "   " }),
    )
    .await;
    assert!(blank["data"]["location"].is_null());

    // Out-of-range, non-finite, malformed and non-string values are rejected.
    for invalid in [
        json!("90.1,0"),
        json!("-90.1,0"),
        json!("0,180.1"),
        json!("0,-180.1"),
        json!("NaN,0"),
        json!("0,inf"),
        json!("1,2,3"),
        json!("invalid_geo"),
        json!([37.7749, -122.4194]),
        json!({ "lat": 37.7749, "lng": -122.4194 }),
    ] {
        let res = app
            .post_json(
                "/api/collections/places/records",
                json!({ "data": { "name": "Bad", "location": invalid } }),
                None,
            )
            .await;
        let status = res.status();
        let body = body_json(res).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "expected {invalid} to be rejected, got {status}: {body}"
        );
    }

    // PATCH validates and normalizes too.
    let patched = expect(
        app.patch_json(
            &format!("/api/collections/places/records/{id}"),
            json!({ "data": { "location": " 40.7128 , -74.0060 " } }),
            &token,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(patched["data"]["location"], "40.7128,-74.006");

    let bad_patch = app
        .patch_json(
            &format!("/api/collections/places/records/{id}"),
            json!({ "data": { "location": "999,999" } }),
            &token,
        )
        .await;
    assert_eq!(bad_patch.status(), StatusCode::BAD_REQUEST);

    // Clearing an optional value works.
    let cleared = expect(
        app.patch_json(
            &format!("/api/collections/places/records/{id}"),
            json!({ "data": { "location": null } }),
            &token,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    assert!(cleared["data"]["location"].is_null());

    // Required geopoints reject missing and blank values.
    let missing = app
        .post_json(
            "/api/collections/strict_places/records",
            json!({ "data": { "name": "NoLocation" } }),
            None,
        )
        .await;
    assert_eq!(missing.status(), StatusCode::BAD_REQUEST);

    let blank_required = app
        .post_json(
            "/api/collections/strict_places/records",
            json!({ "data": { "name": "Blank", "location": " " } }),
            None,
        )
        .await;
    assert_eq!(blank_required.status(), StatusCode::BAD_REQUEST);

    let valid_required = create_record_api(
        &app,
        "strict_places",
        json!({ "name": "Valid", "location": "1,2" }),
    )
    .await;
    assert_eq!(valid_required["data"]["location"], "1,2");
}

#[tokio::test]
async fn test_geopoint_filters_use_normalized_literals_and_numeric_order() {
    let (app, token) = setup().await;

    create_collection(
        &app,
        "cities",
        vec![
            json!({ "name": "name", "type": "text" }),
            json!({ "name": "location", "type": "geopoint", "index": true }),
        ],
        &token,
    )
    .await;

    for (name, location) in [
        ("A", Some("2,0")),
        ("B", Some("10,0")),
        ("C", Some("10,5")),
        ("D", Some("9,100")),
        ("E", Some("-5,-10")),
        ("F", None),
    ] {
        create_record_api(
            &app,
            "cities",
            json!({ "name": name, "location": location }),
        )
        .await;
    }

    // Equality canonicalises the filter literal and matches stored data.
    let body = expect(
        app.get_auth(
            "/api/collections/cities/records?filter=location = ' 10.0 , 0.0 '",
            &token,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let names: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["data"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["B"]);

    // Ordering compares latitude/longitude numerically, not as text.
    let body = expect(
        app.get_auth(
            "/api/collections/cities/records?filter=location > '9,0'",
            &token,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let mut names: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["data"]["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, vec!["B", "C", "D"]);

    let body = expect(
        app.get_auth(
            "/api/collections/cities/records?filter=location < '0,0'",
            &token,
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let names: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["data"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["E"]);

    // Sorting orders numerically by latitude then longitude, nulls last on ASC.
    let body = expect(
        app.get_auth("/api/collections/cities/records?sort=location", &token)
            .await,
        StatusCode::OK,
    )
    .await;
    let names: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["data"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["E", "A", "D", "B", "C", "F"]);

    let body = expect(
        app.get_auth("/api/collections/cities/records?sort=-location", &token)
            .await,
        StatusCode::OK,
    )
    .await;
    let names: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["data"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["F", "C", "B", "D", "A", "E"]);

    // Invalid geopoint filter literals fail with a validation error instead
    // of silently returning wrong rows.
    for filter in ["location = '200,0'", "location > 'abc,def'"] {
        let res = app
            .get_auth(
                &format!("/api/collections/cities/records?filter={filter}"),
                &token,
            )
            .await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "filter: {filter}");
    }

    // Invalid geopoint literals in saved rules are rejected at collection save.
    let res = app
        .patch_json(
            "/api/collections/cities",
            json!({ "list_rule": "location = '200,0'" }),
            &token,
        )
        .await;
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
}
