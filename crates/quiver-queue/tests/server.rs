//! The queue server as devices see it: over HTTP, with the shared token.

use std::time::{Duration, SystemTime};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use quiver_queue::{Config, Queue};
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKEN: &str = "secret-token";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

async fn queue() -> Queue {
    Queue::open_in_memory(Config {
        token: TOKEN.into(),
        max_age: 90 * DAY,
    })
    .await
    .unwrap()
}

fn request(method: &str, path: &str, body: Option<Value>) -> Request<Body> {
    let builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"));
    match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    }
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

/// Uploads `body` (base64) for `to`; returns the entry id.
async fn upload(app: &Router, to: &[&str], body: &str) -> i64 {
    let (status, reply) = send(
        app,
        request("POST", "/v1/entries", Some(json!({"to": to, "body": body}))),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    reply["id"].as_i64().unwrap()
}

async fn inbox(app: &Router, device: &str) -> Vec<(i64, String)> {
    let (status, reply) = send(app, request("GET", &format!("/v1/inbox/{device}"), None)).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    reply
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["id"].as_i64().unwrap(),
                entry["body"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

async fn ack(app: &Router, device: &str, ids: &[i64]) {
    let (status, reply) = send(
        app,
        request(
            "POST",
            &format!("/v1/inbox/{device}/ack"),
            Some(json!({ "ids": ids })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{reply}");
}

#[tokio::test]
async fn ping_answers_with_the_token() {
    let app = queue().await.router();

    let (status, _) = send(&app, request("GET", "/v1/ping", None)).await;

    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn the_health_check_answers_without_a_token() {
    let app = queue().await.router();
    let health = Request::builder()
        .uri("/healthz")
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(health).await.unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"ok");
}

#[tokio::test]
async fn every_route_refuses_a_missing_or_wrong_token() {
    let app = queue().await.router();
    let routes = [
        ("GET", "/v1/ping", None),
        ("GET", "/v1/inbox/bbbb", None),
        (
            "POST",
            "/v1/entries",
            Some(json!({"to": ["bbbb"], "body": "AAAA"})),
        ),
        ("POST", "/v1/inbox/bbbb/ack", Some(json!({"ids": [1]}))),
        ("POST", "/v1/forget", Some(json!({"devices": ["bbbb"]}))),
    ];

    for (method, path, body) in routes {
        let mut wrong = request(method, path, body.clone());
        wrong
            .headers_mut()
            .insert(header::AUTHORIZATION, "Bearer wrong-token".parse().unwrap());
        let mut missing = request(method, path, body);
        missing.headers_mut().remove(header::AUTHORIZATION);

        assert_eq!(
            send(&app, wrong).await.0,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
        assert_eq!(
            send(&app, missing).await.0,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
}

#[tokio::test]
async fn an_entry_reaches_only_the_devices_it_is_for() {
    let app = queue().await.router();

    let id = upload(&app, &["bbbb", "cccc"], "c2VhbGVk").await;

    assert_eq!(inbox(&app, "bbbb").await, [(id, "c2VhbGVk".to_owned())]);
    assert_eq!(inbox(&app, "cccc").await, [(id, "c2VhbGVk".to_owned())]);
    assert!(inbox(&app, "dddd").await.is_empty());
}

#[tokio::test]
async fn the_inbox_lists_oldest_first() {
    let app = queue().await.router();

    let first = upload(&app, &["bbbb"], "Zmlyc3Q=").await;
    let second = upload(&app, &["bbbb"], "c2Vjb25k").await;

    let ids: Vec<i64> = inbox(&app, "bbbb").await.into_iter().map(|e| e.0).collect();
    assert_eq!(ids, [first, second]);
}

#[tokio::test]
async fn an_entry_is_deleted_once_every_device_acks_it() {
    let queue = queue().await;
    let app = queue.router();
    let id = upload(&app, &["bbbb", "cccc"], "c2VhbGVk").await;

    ack(&app, "bbbb", &[id]).await;
    assert!(inbox(&app, "bbbb").await.is_empty());
    assert_eq!(queue.entries().await.unwrap(), 1, "C has not acked yet");

    ack(&app, "cccc", &[id]).await;
    assert_eq!(queue.entries().await.unwrap(), 0);
}

#[tokio::test]
async fn acking_an_entry_for_another_device_changes_nothing() {
    let queue = queue().await;
    let app = queue.router();
    let id = upload(&app, &["bbbb"], "c2VhbGVk").await;

    ack(&app, "cccc", &[id]).await;

    assert_eq!(inbox(&app, "bbbb").await.len(), 1);
}

#[tokio::test]
async fn forgetting_a_removed_device_stops_waiting_for_it() {
    let queue = queue().await;
    let app = queue.router();
    let id = upload(&app, &["bbbb", "gone"], "c2VhbGVk").await;
    upload(&app, &["gone"], "b25seQ==").await;
    ack(&app, "bbbb", &[id]).await;

    let (status, _) = send(
        &app,
        request("POST", "/v1/forget", Some(json!({"devices": ["gone"]}))),
    )
    .await;

    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(inbox(&app, "gone").await.is_empty());
    assert_eq!(queue.entries().await.unwrap(), 0);
}

#[tokio::test]
async fn entries_older_than_the_max_age_expire() {
    let queue = queue().await;
    let app = queue.router();
    upload(&app, &["bbbb"], "c2VhbGVk").await;

    assert_eq!(queue.purge(SystemTime::now() + 89 * DAY).await.unwrap(), 0);
    assert_eq!(queue.purge(SystemTime::now() + 91 * DAY).await.unwrap(), 1);

    assert_eq!(queue.entries().await.unwrap(), 0);
    assert!(inbox(&app, "bbbb").await.is_empty());
}

#[tokio::test]
async fn an_entry_needs_a_device_and_a_base64_body() {
    let app = queue().await.router();

    for body in [
        json!({"to": [], "body": "c2VhbGVk"}),
        json!({"to": ["bbbb"], "body": "not base64!"}),
        json!({"to": [""], "body": "c2VhbGVk"}),
    ] {
        let (status, _) = send(&app, request("POST", "/v1/entries", Some(body.clone()))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
}

#[tokio::test]
async fn the_inbox_pages_after_an_id() {
    let app = queue().await.router();
    let first = upload(&app, &["bbbb"], "Zmlyc3Q=").await;
    let second = upload(&app, &["bbbb"], "c2Vjb25k").await;

    let (status, reply) = send(
        &app,
        request("GET", &format!("/v1/inbox/bbbb?after={first}"), None),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(reply, json!([{"id": second, "body": "c2Vjb25k"}]));
}

#[tokio::test]
async fn entries_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queue.db");
    let config = || Config {
        token: TOKEN.into(),
        max_age: 90 * DAY,
    };
    let id = upload(
        &Queue::open(&path, config()).await.unwrap().router(),
        &["bbbb"],
        "c2VhbGVk",
    )
    .await;

    let app = Queue::open(&path, config()).await.unwrap().router();

    assert_eq!(inbox(&app, "bbbb").await, [(id, "c2VhbGVk".to_owned())]);
}
