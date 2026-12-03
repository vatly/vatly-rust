//! An in-memory mock of the Vatly API, written from the OpenAPI spec.
//!
//! It answers the `/v1` endpoints the crates use with spec-shaped JSON, keeps state per key
//! mode, replays idempotent requests, records every request, and delivers signed webhooks
//! when state changes. It also serves a hosted checkout page with a Pay button, so a browser can
//! walk through a purchase end to end.
//!
//! This is a test tool, not part of the published crates. Prices are tax-exclusive with 21% VAT.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Request, State as AxumState};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde_json::{Value, json};

/// One request the mock received.
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub method: String,
    /// The path with its query, such as `/v1/subscriptions/x?immediately=true`.
    pub path: String,
    pub headers: HeaderMap,
    pub body: Option<Value>,
}

impl RecordedRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
}

/// A signed delivery the mock queued because no webhook URL is set.
#[derive(Debug, Clone)]
pub struct QueuedDelivery {
    pub event_name: String,
    /// The raw JSON body.
    pub body: String,
    /// The `Vatly-Signature` header.
    pub signature: String,
}

/// One webhook the mock sent.
#[derive(Debug, Clone)]
pub struct Delivery {
    pub event_name: String,
    pub entity_id: String,
    /// The receiver's status, or `None` when it could not be reached.
    pub status: Option<u16>,
}

/// (authorization, method and path, key) and (first body, status, response).
type ReplayKey = (String, String, String);
type Replay = (Option<Value>, u16, Value);

#[derive(Default)]
struct State {
    base_url: String,
    resources: BTreeMap<String, Value>,
    idempotency: HashMap<ReplayKey, Replay>,
    requests: Vec<RecordedRequest>,
    failures: VecDeque<(u16, Value, Option<u64>)>,
    webhook: Option<(String, String)>,
    deliveries: Vec<Delivery>,
    outbox: Vec<QueuedDelivery>,
    outbox_secret: Option<String>,
    invoice_counter: u32,
}

/// A running mock. It stops when the process ends.
#[derive(Clone)]
pub struct MockVatly {
    /// The base URL to give a client, such as `http://127.0.0.1:49152`.
    pub url: String,
    state: Arc<Mutex<State>>,
    http: reqwest::Client,
}

type Pending = Vec<(String, String, String, bool, Value)>;

fn now() -> String {
    jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

fn later(days: i64) -> String {
    (jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * days))
        .strftime("%Y-%m-%dT%H:%M:%S+00:00")
        .to_string()
}

fn new_id(prefix: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut bytes = [0u8; 22];
    getrandom::fill(&mut bytes).expect("random bytes");
    let tail: String = bytes.iter().map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char).collect();
    format!("{prefix}_{tail}")
}

fn money(cents: i64) -> Value {
    json!({"value": format!("{}{}.{:02}", if cents < 0 { "-" } else { "" }, cents.abs() / 100, cents.abs() % 100), "currency": "EUR"})
}

fn cents(value: &Value) -> i64 {
    vatly_api::Money::new("EUR", value["value"].as_str().unwrap_or("0")).to_cents()
}

fn link(href: String) -> Value {
    json!({"href": href, "type": "application/json"})
}

fn error(status: u16, message: &str) -> (u16, Value) {
    (status, json!({"message": message, "details": {}}))
}

fn invalid(field: &str, message: &str) -> (u16, Value) {
    (422, json!({"message": message, "errors": {field: [message]}}))
}

fn vat(cents: i64) -> i64 {
    (cents * 21 + 50) / 100
}

fn tax_summary(tax: i64) -> Value {
    json!([{"taxRate": {"name": "VAT", "percentage": 21, "taxablePercentage": 100}, "amount": money(tax)}])
}

impl MockVatly {
    /// Start on a free port on localhost.
    pub async fn start() -> Self {
        Self::start_on(SocketAddr::from(([127, 0, 0, 1], 0))).await
    }

    pub async fn start_on(addr: SocketAddr) -> Self {
        let listener = tokio::net::TcpListener::bind(addr).await.expect("bind the mock");
        let url = format!("http://{}", listener.local_addr().expect("local address"));
        let state = Arc::new(Mutex::new(State { base_url: url.clone(), ..State::default() }));
        let mock = Self { url, state, http: reqwest::Client::new() };
        let app = Router::new().fallback(handle).with_state(mock.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.expect("serve the mock") });
        mock
    }

    /// Deliver signed webhooks to `url`.
    pub fn webhooks_to(&self, url: impl Into<String>, secret: impl Into<String>) -> &Self {
        self.state.lock().unwrap().webhook = Some((url.into(), secret.into()));
        self
    }

    /// Answer the next API request with this error, before handling it.
    pub fn fail_next(&self, status: u16, body: Value, retry_after: Option<u64>) {
        self.state.lock().unwrap().failures.push_back((status, body, retry_after));
    }

    /// Without a webhook URL, sign deliveries with `secret` and queue them; take them with
    /// [`take_outbox`](Self::take_outbox) and post them yourself, such as through an in-process
    /// application's router.
    pub fn queue_webhooks(&self, secret: impl Into<String>) -> &Self {
        self.state.lock().unwrap().outbox_secret = Some(secret.into());
        self
    }

    /// The queued deliveries, in the order they happened, emptying the queue.
    pub fn take_outbox(&self) -> Vec<QueuedDelivery> {
        std::mem::take(&mut self.state.lock().unwrap().outbox)
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.state.lock().unwrap().requests.clone()
    }

    pub fn deliveries(&self) -> Vec<Delivery> {
        self.state.lock().unwrap().deliveries.clone()
    }

    /// A stored resource by ID, as the API would return it.
    pub fn resource(&self, id: &str) -> Option<Value> {
        self.state.lock().unwrap().resources.get(id).cloned()
    }

    /// Add an active monthly subscription plan with a tax-exclusive price in cents.
    pub fn add_plan(&self, name: &str, price_cents: i64, testmode: bool) -> String {
        let id = new_id("subscription_plan");
        let mut state = self.state.lock().unwrap();
        let plan = json!({
            "id": id, "resource": "subscription_plan", "testmode": testmode, "name": name,
            "description": format!("{name} plan"), "basePrice": money(price_cents), "taxBehavior": "exclusive",
            "interval": "month", "intervalCount": 1, "productType": "saas", "status": "active",
            "archivedAt": null, "pendingUpdates": null, "updateStatus": null, "createdAt": now(),
            "links": {"self": link(format!("{}/v1/subscription-plans/{id}", state.base_url))},
        });
        state.resources.insert(id.clone(), plan);
        id
    }

    /// Add an active one-off product with a tax-exclusive price in cents.
    pub fn add_product(&self, name: &str, price_cents: i64, testmode: bool) -> String {
        let id = new_id("one_off_product");
        let mut state = self.state.lock().unwrap();
        let product = json!({
            "id": id, "resource": "one_off_product", "testmode": testmode, "name": name,
            "description": name, "basePrice": money(price_cents), "taxBehavior": "exclusive",
            "productType": "ebook", "status": "active", "archivedAt": null, "pendingUpdates": null,
            "updateStatus": null, "createdAt": now(),
            "links": {"self": link(format!("{}/v1/one-off-products/{id}", state.base_url))},
        });
        state.resources.insert(id.clone(), product);
        id
    }

    /// Pay a checkout as the hosted page's Pay button does, and deliver its webhooks. Returns
    /// the order ID.
    pub async fn pay_checkout(&self, checkout_id: &str, email: &str) -> Result<String, String> {
        let (order_id, pending) = {
            let mut state = self.state.lock().unwrap();
            pay(&mut state, checkout_id, email)?
        };
        self.deliver(pending).await;
        Ok(order_id)
    }

    async fn deliver(&self, pending: Pending) {
        let (target, queue_secret) = {
            let state = self.state.lock().unwrap();
            (state.webhook.clone(), state.outbox_secret.clone())
        };
        for (event_name, entity_type, entity_id, testmode, object) in pending {
            let id = new_id("webhook_event");
            let body = json!({
                "id": id, "resource": "webhook_event", "eventName": event_name, "reason": null,
                "entityType": entity_type, "entityId": entity_id, "object": object,
                "createdAt": now(), "testmode": testmode,
            })
            .to_string();
            let Some((url, secret)) = target.clone() else {
                if let Some(secret) = &queue_secret {
                    let signature =
                        vatly_api::webhooks::signature_header(&body, secret, jiff::Timestamp::now().as_second());
                    self.state.lock().unwrap().outbox.push(QueuedDelivery { event_name, body, signature });
                }
                continue;
            };
            let signature = vatly_api::webhooks::signature_header(&body, &secret, jiff::Timestamp::now().as_second());
            let status = self
                .http
                .post(&url)
                .header("Content-Type", "application/json")
                .header(vatly_api::webhooks::SIGNATURE_HEADER, signature)
                .header(vatly_api::webhooks::EVENT_ID_HEADER, &id)
                .body(body)
                .send()
                .await
                .ok()
                .map(|response| response.status().as_u16());
            self.state.lock().unwrap().deliveries.push(Delivery { event_name, entity_id, status });
        }
    }
}

fn testmode_of(headers: &HeaderMap) -> Option<bool> {
    let auth = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let key = auth.strip_prefix("Bearer ")?;
    if key.starts_with("test_") && key.len() >= 23 {
        Some(true)
    } else if key.starts_with("live_") && key.len() >= 23 {
        Some(false)
    } else {
        None
    }
}

async fn handle(AxumState(mock): AxumState<MockVatly>, request: Request) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let path_and_query = request.uri().path_and_query().map(|p| p.to_string()).unwrap_or_default();
    let query: HashMap<String, String> = request.uri().query().map(url_pairs).unwrap_or_default();
    let headers = request.headers().clone();
    let bytes: Bytes = axum::body::to_bytes(request.into_body(), 1 << 20).await.unwrap_or_default();

    // The hosted pages, outside the API.
    if let Some(checkout_id) = path.strip_prefix("/checkout/") {
        if let Some(checkout_id) = checkout_id.strip_suffix("/pay") {
            let email = url_pairs(&String::from_utf8_lossy(&bytes))
                .remove("email")
                .unwrap_or_else(|| "customer@example.test".into());
            return match mock.pay_checkout(checkout_id, &email).await {
                Ok(_) => {
                    let redirect =
                        mock.resource(checkout_id).and_then(|c| c["redirectUrlSuccess"].as_str().map(str::to_owned));
                    Redirect::to(&redirect.unwrap_or_else(|| "/".into())).into_response()
                }
                Err(message) => (StatusCode::UNPROCESSABLE_ENTITY, message).into_response(),
            };
        }
        return checkout_page(&mock, checkout_id);
    }
    if let Some(page) = path.strip_prefix("/hosted/") {
        return Html(format!("<!doctype html><title>Vatly mock</title><h1>Hosted page: {page}</h1><p>The Vatly mock does not render this page.</p>")).into_response();
    }

    let body: Option<Value> = if bytes.is_empty() { None } else { serde_json::from_slice(&bytes).ok() };
    mock.state.lock().unwrap().requests.push(RecordedRequest {
        method: method.to_string(),
        path: path_and_query,
        headers: headers.clone(),
        body: body.clone(),
    });

    let Some(testmode) = testmode_of(&headers) else {
        return respond(401, json!({"message": "Unauthenticated."}), None, false);
    };
    if let Some((status, body, retry_after)) = mock.state.lock().unwrap().failures.pop_front() {
        return respond(status, body, retry_after, false);
    }
    if !bytes.is_empty() && body.is_none() {
        return respond(400, json!({"message": "The body is not valid JSON."}), None, false);
    }

    let auth = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
    let idempotency_key = headers.get("Idempotency-Key").and_then(|v| v.to_str().ok()).map(str::to_owned);
    let replay_key = idempotency_key.map(|key| (auth, format!("{method} {}", path), key));
    if let Some(replay_key) = &replay_key
        && let Some((first_body, status, response)) = mock.state.lock().unwrap().idempotency.get(replay_key).cloned()
    {
        if first_body != body {
            return respond(409, json!({"message": "The idempotency key was used with another request."}), None, false);
        }
        return respond(status, response, None, true);
    }

    let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
    let (status, response, pending) = {
        let mut state = mock.state.lock().unwrap();
        let mut pending = Pending::new();
        let (status, response) = match segments.as_slice() {
            ["v1", rest @ ..] => route(&mut state, &method, rest, &query, body.as_ref(), testmode, &mut pending),
            _ => error(404, "Not found."),
        };
        if let Some(replay_key) = replay_key
            && status < 500
        {
            state.idempotency.insert(replay_key, (body.clone(), status, response.clone()));
        }
        (status, response, pending)
    };
    mock.deliver(pending).await;
    respond(status, response, None, false)
}

fn url_pairs(query: &str) -> HashMap<String, String> {
    query.split('&').filter_map(|pair| pair.split_once('=')).map(|(k, v)| (decode(k), decode(v))).collect()
}

fn decode(value: &str) -> String {
    let bytes = value.replace('+', " ").into_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn respond(status: u16, body: Value, retry_after: Option<u64>, replayed: bool) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = if status == StatusCode::NO_CONTENT {
        status.into_response()
    } else {
        (status, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
    };
    if let Some(seconds) = retry_after {
        response.headers_mut().insert(header::RETRY_AFTER, seconds.to_string().parse().unwrap());
    }
    if replayed {
        response.headers_mut().insert("Idempotent-Replayed", "true".parse().unwrap());
    }
    response
}

fn find<'a>(state: &'a mut State, id: &str, resource: &str, testmode: bool) -> Result<&'a mut Value, (u16, Value)> {
    match state.resources.get_mut(id) {
        Some(value) if value["resource"] == resource && value["testmode"] == testmode => Ok(value),
        _ => Err(error(404, &format!("No {resource} exists with id {id}."))),
    }
}

fn page(
    state: &State,
    resource: &str,
    testmode: bool,
    query: &HashMap<String, String>,
    filter: impl Fn(&Value) -> bool,
) -> Value {
    let limit: usize = query.get("limit").and_then(|l| l.parse().ok()).unwrap_or(10).clamp(1, 100);
    let mut items: Vec<&Value> = state
        .resources
        .values()
        .filter(|v| v["resource"] == resource && v["testmode"] == testmode && filter(v))
        .collect();
    items.sort_by(|a, b| {
        b["createdAt"].as_str().cmp(&a["createdAt"].as_str()).then(a["id"].as_str().cmp(&b["id"].as_str()))
    });
    if let Some(after) = query.get("startingAfter")
        && let Some(position) = items.iter().position(|v| v["id"] == after.as_str())
    {
        items.drain(..=position);
    }
    let more = items.len() > limit;
    items.truncate(limit);
    let base = format!("{}/v1/{}", state.base_url, resource.replace('_', "-") + "s");
    json!({
        "data": items.iter().map(|item| public(item)).collect::<Vec<_>>(), "count": items.len(),
        "links": {
            "self": link(base.clone()),
            "next": if more { link(format!("{base}?startingAfter={}", items.last().unwrap()["id"].as_str().unwrap())) } else { Value::Null },
            "prev": null,
        },
    })
}

type Outcome = (u16, Value);

fn route(
    state: &mut State,
    method: &Method,
    path: &[&str],
    query: &HashMap<String, String>,
    body: Option<&Value>,
    testmode: bool,
    pending: &mut Pending,
) -> Outcome {
    let empty = json!({});
    let body = body.unwrap_or(&empty);
    let result: Result<Outcome, Outcome> = (|| {
        Ok(match (method.as_str(), path) {
            ("GET", ["customers"]) => {
                let email = query.get("email").cloned();
                (
                    200,
                    page(state, "customer", testmode, query, |c| {
                        email.as_ref().is_none_or(|e| c["email"] == e.as_str())
                    }),
                )
            }
            ("POST", ["customers"]) => create_customer(state, body, testmode)?,
            ("GET", ["customers", id]) => (200, find(state, id, "customer", testmode)?.clone()),
            ("PATCH", ["customers", id]) => {
                let customer = find(state, id, "customer", testmode)?;
                for field in ["email", "name"] {
                    if let Some(value) = body.get(field) {
                        customer[field] = value.clone();
                    }
                }
                (200, customer.clone())
            }
            ("POST", ["customers", id, "portal-sessions"]) => {
                find(state, id, "customer", testmode)?;
                (
                    201,
                    json!({"url": format!("{}/hosted/portal/{id}", state.base_url), "expiresAt": later(1), "returnUrl": body.get("returnUrl").cloned().unwrap_or(Value::Null)}),
                )
            }
            ("GET", ["customers", id, "subscriptions"]) => {
                find(state, id, "customer", testmode)?;
                (200, page(state, "subscription", testmode, query, |s| s["customerId"] == *id))
            }
            ("GET", ["subscription-plans"]) => {
                (200, page(state, "subscription_plan", testmode, query, |p| p["archivedAt"].is_null()))
            }
            ("GET", ["subscription-plans", id]) => (200, find(state, id, "subscription_plan", testmode)?.clone()),
            ("GET", ["one-off-products"]) => {
                (200, page(state, "one_off_product", testmode, query, |p| p["archivedAt"].is_null()))
            }
            ("GET", ["one-off-products", id]) => (200, find(state, id, "one_off_product", testmode)?.clone()),
            ("POST", ["checkouts"]) => create_checkout(state, body, testmode)?,
            ("GET", ["checkouts"]) => (200, page(state, "checkout", testmode, query, |_| true)),
            ("GET", ["checkouts", id]) => (200, public(find(state, id, "checkout", testmode)?)),
            ("GET", ["orders"]) => (200, page(state, "order", testmode, query, |_| true)),
            ("GET", ["orders", id]) => (200, find(state, id, "order", testmode)?.clone()),
            ("POST", ["orders", id, "refunds", "full"]) => full_refund(state, id, body, testmode, pending)?,
            ("GET", ["orders", id, "refunds"]) => {
                find(state, id, "order", testmode)?;
                (200, page(state, "refund", testmode, query, |r| r["originalOrderId"] == *id))
            }
            ("GET", ["refunds", id]) => (200, find(state, id, "refund", testmode)?.clone()),
            ("GET", ["subscriptions"]) => (200, page(state, "subscription", testmode, query, |_| true)),
            ("GET", ["subscriptions", id]) => (200, find(state, id, "subscription", testmode)?.clone()),
            ("PATCH", ["subscriptions", id]) => update_subscription(state, id, body, testmode, pending)?,
            ("DELETE", ["subscriptions", id]) => {
                let immediately = query.get("immediately").is_some_and(|v| v == "true" || v == "1");
                let subscription = find(state, id, "subscription", testmode)?;
                if subscription["status"] == "canceled" {
                    return Err(error(422, "The subscription is already canceled."));
                }
                subscription["canceledAt"] = json!(now());
                subscription["cancellationReason"] = json!("merchant_request");
                subscription["scheduledUpdate"] = Value::Null;
                let event = if immediately {
                    subscription["status"] = json!("canceled");
                    subscription["endedAt"] = json!(now());
                    "subscription.canceled_immediately"
                } else {
                    subscription["status"] = json!("on_grace_period");
                    "subscription.canceled_with_grace_period"
                };
                pending.push((event.into(), "subscription".into(), id.to_string(), testmode, subscription.clone()));
                (204, Value::Null)
            }
            ("POST", ["subscriptions", id, "resume"]) => {
                let subscription = find(state, id, "subscription", testmode)?;
                if subscription["status"] != "on_grace_period" {
                    return Err(error(422, "Only a subscription on its grace period can be resumed."));
                }
                subscription["status"] = json!("active");
                subscription["canceledAt"] = Value::Null;
                subscription["cancellationReason"] = Value::Null;
                pending.push((
                    "subscription.resumed".into(),
                    "subscription".into(),
                    id.to_string(),
                    testmode,
                    subscription.clone(),
                ));
                (200, subscription.clone())
            }
            ("POST", ["subscriptions", id, "billing-update-link"]) => {
                find(state, id, "subscription", testmode)?;
                for field in ["redirectUrlSuccess", "redirectUrlCanceled"] {
                    if !body[field].is_string() {
                        return Err(invalid(field, &format!("The {field} field is required.")));
                    }
                }
                (200, json!({"href": format!("{}/hosted/billing/{id}", state.base_url), "type": "text/html"}))
            }
            ("POST", ["test-helpers", "subscriptions", id, "fast-forward-renewal"]) => {
                renew(state, id, body, testmode, pending)?
            }
            ("GET", ["webhook-endpoints"]) => (200, page(state, "webhook_endpoint", testmode, query, |_| true)),
            _ => return Err(error(404, "Not found.")),
        })
    })();
    result.unwrap_or_else(|failure| failure)
}

fn create_customer(state: &mut State, body: &Value, testmode: bool) -> Result<Outcome, Outcome> {
    let Some(email) = body["email"].as_str().filter(|e| e.contains('@')) else {
        return Err(invalid("email", "The email field must be a valid email address."));
    };
    if let Some(existing) = state
        .resources
        .values()
        .find(|c| c["resource"] == "customer" && c["testmode"] == testmode && c["email"] == email)
    {
        return Ok((200, existing.clone()));
    }
    let id = new_id("customer");
    let customer = json!({
        "id": id, "resource": "customer", "testmode": testmode, "email": email,
        "name": body.get("name").cloned().unwrap_or(Value::Null), "createdAt": now(),
        "metadata": body.get("metadata").cloned().unwrap_or(json!([])),
        "links": {"self": link(format!("{}/v1/customers/{id}", state.base_url))},
    });
    state.resources.insert(id, customer.clone());
    Ok((201, customer))
}

fn create_checkout(state: &mut State, body: &Value, testmode: bool) -> Result<Outcome, Outcome> {
    for field in ["redirectUrlSuccess", "redirectUrlCanceled"] {
        if !body[field].as_str().is_some_and(|url| url.starts_with("http")) {
            return Err(invalid(field, &format!("The {field} field must be a valid URL.")));
        }
    }
    let Some(products) = body["products"].as_array().filter(|p| !p.is_empty()) else {
        return Err(invalid("products", "The products field is required."));
    };
    for (index, product) in products.iter().enumerate() {
        let id = product["id"].as_str().unwrap_or_default();
        let known = state.resources.get(id).is_some_and(|p| {
            (p["resource"] == "subscription_plan" || p["resource"] == "one_off_product") && p["testmode"] == testmode
        });
        if !known {
            return Err(invalid(&format!("products.{index}.id"), "The selected product is invalid."));
        }
    }
    if let Some(customer_id) = body["customerId"].as_str() {
        find(state, customer_id, "customer", testmode)?;
    }
    if let Some(discounts) = body["discounts"].as_array() {
        if discounts.len() > 1 {
            return Err(invalid("discounts", "The discounts field must not have more than 1 items."));
        }
        if let Some(discount) = discounts.first() {
            match (discount.get("percentage"), discount.get("amount")) {
                (Some(p), None) => {
                    let p: f64 = p.as_f64().or_else(|| p.as_str().and_then(|s| s.parse().ok())).unwrap_or(-1.0);
                    if !(p > 0.0 && p < 100.0) {
                        return Err(invalid("discounts.0.percentage", "The percentage must be above 0 and below 100."));
                    }
                }
                (None, Some(amount)) if amount["currency"] == "EUR" => {}
                _ => return Err(invalid("discounts.0", "A discount needs a percentage or an EUR amount, not both.")),
            }
        }
    }
    let id = new_id("checkout");
    let checkout = json!({
        "id": id, "resource": "checkout", "customerId": body.get("customerId").cloned().unwrap_or(Value::Null),
        "orderId": null, "testmode": testmode, "redirectUrlSuccess": body["redirectUrlSuccess"],
        "redirectUrlCanceled": body["redirectUrlCanceled"], "metadata": body.get("metadata").cloned().unwrap_or(json!([])),
        "locale": body.get("locale").cloned().unwrap_or(Value::Null), "status": "created", "expiresAt": later(1),
        "createdAt": now(),
        "links": {
            "checkoutUrl": {"href": format!("{}/checkout/{id}", state.base_url), "type": "text/html"},
            "self": link(format!("{}/v1/checkouts/{id}", state.base_url)), "order": null,
        },
        // Kept for paying the checkout; removed from responses below.
        "_request": body,
    });
    state.resources.insert(id.clone(), checkout);
    Ok((201, public(&state.resources[&id])))
}

fn public(value: &Value) -> Value {
    let mut value = value.clone();
    if let Some(map) = value.as_object_mut() {
        map.retain(|key, _| !key.starts_with('_'));
    }
    value
}

fn checkout_page(mock: &MockVatly, checkout_id: &str) -> Response {
    let Some(checkout) = mock.resource(checkout_id) else {
        return (StatusCode::NOT_FOUND, "No such checkout").into_response();
    };
    let lines: String = checkout["_request"]["products"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| mock.resource(p["id"].as_str()?).map(|product| (p, product)))
        .map(|(p, product)| {
            format!(
                "<li>{} × {} — €{} excl. VAT</li>",
                p["quantity"].as_u64().unwrap_or(1),
                product["name"].as_str().unwrap_or(""),
                product["basePrice"]["value"].as_str().unwrap_or("")
            )
        })
        .collect();
    let discount = checkout["_request"]["discounts"][0]
        .as_object()
        .map(|d| {
            format!(
                "<p class=discount>Discount: {} {}</p>",
                d.get("description").and_then(Value::as_str).unwrap_or(""),
                d.get("percentage")
                    .map(|p| format!("{}%", p.as_str().map(str::to_owned).unwrap_or_else(|| p.to_string())))
                    .unwrap_or_default()
            )
        })
        .unwrap_or_default();
    Html(format!(
        r#"<!doctype html><html><head><title>Vatly mock checkout</title><style>body{{font-family:system-ui;max-width:28rem;margin:3rem auto;color:#111}}.card{{border:1px solid #ddd;border-radius:12px;padding:1.5rem}}button{{background:#111;color:#fff;border:0;border-radius:8px;padding:.7rem 1.2rem;font-size:1rem}}input{{padding:.5rem;width:100%;box-sizing:border-box;margin:.3rem 0 1rem}}.badge{{background:#fde68a;border-radius:6px;padding:.1rem .4rem;font-size:.8rem}}</style></head>
<body><div class=card><p><span class=badge>Vatly mock · test mode</span></p><h1>Checkout</h1><ul>{lines}</ul>{discount}<p>Status: <strong>{status}</strong></p>
<form method=post action="/checkout/{checkout_id}/pay"><label>Email<input name=email value="customer@example.test"></label><button>Pay with test card</button></form>
<p><a href="{cancel}">Cancel</a></p></div></body></html>"#,
        status = checkout["status"].as_str().unwrap_or(""),
        cancel = checkout["redirectUrlCanceled"].as_str().unwrap_or("/"),
    ))
    .into_response()
}

fn pay(state: &mut State, checkout_id: &str, email: &str) -> Result<(String, Pending), String> {
    let checkout = state.resources.get(checkout_id).cloned().ok_or("No such checkout")?;
    if checkout["status"] != "created" {
        return Err(format!("The checkout is {}", checkout["status"]));
    }
    let testmode = checkout["testmode"].as_bool().unwrap_or(true);
    let request = checkout["_request"].clone();
    let customer_id = match checkout["customerId"].as_str() {
        Some(id) => id.to_owned(),
        None => create_customer(state, &json!({"email": email}), testmode).map_err(|e| e.1.to_string())?.1["id"]
            .as_str()
            .unwrap()
            .to_owned(),
    };
    let email = state.resources[&customer_id]["email"].as_str().unwrap_or(email).to_owned();

    let percentage: Option<f64> =
        request["discounts"][0].get("percentage").and_then(|p| p.as_f64().or_else(|| p.as_str()?.parse().ok()));
    let fixed = request["discounts"][0].get("amount").map(cents);
    let order_id = new_id("order");
    let mut pending = Pending::new();
    let mut lines = Vec::new();
    let mut subscriptions = Vec::new();
    let gross: i64 = request["products"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| cents(&state.resources[p["id"].as_str().unwrap()]["basePrice"]) * p["quantity"].as_i64().unwrap_or(1))
        .sum();

    for item in request["products"].as_array().unwrap() {
        let product = state.resources[item["id"].as_str().unwrap()].clone();
        let quantity = item["quantity"].as_i64().unwrap_or(1);
        let base = cents(&product["basePrice"]);
        let before = base * quantity;
        let off = match (percentage, fixed) {
            (Some(p), _) => (before as f64 * p / 100.0).round() as i64,
            (_, Some(amount)) if gross > 0 => amount * before / gross,
            _ => 0,
        };
        let subtotal = before - off;
        let tax = vat(subtotal);
        let mut line = json!({
            "id": new_id("order_line"), "resource": "order_line", "description": product["name"], "quantity": quantity,
            "basePrice": money(base), "total": money(subtotal + tax), "subtotal": money(subtotal), "taxes": tax_summary(tax),
            "discounts": if off > 0 { json!([{"id": "discount_1", "description": request["discounts"][0]["description"], "discountType": if percentage.is_some() { "percentage" } else { "amount" }, "percentage": percentage.map(|p| p.to_string()), "amount": money(off)}]) } else { json!([]) },
            "productType": product["resource"], "productId": product["id"], "relatedResources": null,
        });
        if product["resource"] == "subscription_plan" {
            let subscription_id = new_id("subscription");
            line["relatedResources"] = json!({"subscriptionId": subscription_id});
            subscriptions.push(json!({
                "id": subscription_id, "resource": "subscription", "customerId": customer_id,
                "subscriptionPlanId": product["id"], "testmode": testmode, "name": product["name"],
                "description": product["description"], "billingAddress": {}, "basePrice": product["basePrice"],
                "quantity": quantity, "interval": product["interval"], "intervalCount": product["intervalCount"],
                "status": "active", "cancellationReason": null, "mandate": {"method": "card", "maskedIdentifier": "**** **** **** 4242"},
                "startedAt": now(), "endedAt": null, "canceledAt": null, "renewedAt": now(), "renewedUntil": later(30),
                "nextRenewalAt": later(30), "trialUntil": null, "scheduledUpdate": null,
                "links": {"self": link(format!("{}/v1/subscriptions/{subscription_id}", state.base_url)), "customer": link(format!("{}/v1/customers/{customer_id}", state.base_url))},
            }));
        }
        lines.push(line);
    }

    let order = new_order(state, &order_id, &customer_id, &email, testmode, lines, request.get("metadata").cloned());
    state.resources.insert(order_id.clone(), order.clone());
    let checkout = state.resources.get_mut(checkout_id).unwrap();
    checkout["status"] = json!("paid");
    checkout["customerId"] = json!(customer_id);
    checkout["orderId"] = json!(order_id);
    checkout["links"]["order"] = link(format!("{}/v1/orders/{order_id}", state.base_url));
    let checkout = public(checkout);

    pending.push(("checkout.paid".into(), "checkout".into(), checkout_id.into(), testmode, checkout));
    pending.push(("order.paid".into(), "order".into(), order_id.clone(), testmode, order));
    for subscription in subscriptions {
        let id = subscription["id"].as_str().unwrap().to_owned();
        state.resources.insert(id.clone(), subscription.clone());
        pending.push(("subscription.started".into(), "subscription".into(), id, testmode, subscription));
    }
    Ok((order_id, pending))
}

fn new_order(
    state: &mut State,
    order_id: &str,
    customer_id: &str,
    email: &str,
    testmode: bool,
    lines: Vec<Value>,
    metadata: Option<Value>,
) -> Value {
    let subtotal: i64 = lines.iter().map(|l| cents(&l["subtotal"])).sum();
    let tax: i64 = lines.iter().map(|l| cents(&l["total"]) - cents(&l["subtotal"])).sum();
    let discounts: Vec<Value> = lines.iter().filter_map(|l| l["discounts"].get(0).cloned()).collect();
    let discounts = match discounts.split_first() {
        Some((first, rest)) => {
            let mut total = first.clone();
            total["amount"] = money(discounts.iter().map(|d| cents(&d["amount"])).sum());
            let _ = rest;
            vec![total]
        }
        None => vec![],
    };
    state.invoice_counter += 1;
    json!({
        "id": order_id, "resource": "order", "customerId": customer_id, "testmode": testmode,
        "metadata": metadata.unwrap_or(json!([])), "paymentMethod": "creditcard", "createdAt": now(), "status": "paid",
        "cancellationReason": null, "invoiceNumber": format!("MOCK-{:05}", state.invoice_counter),
        "total": money(subtotal + tax), "subtotal": money(subtotal), "reversedSubtotal": money(0),
        "refundableSubtotal": money(subtotal), "taxSummary": tax_summary(tax), "lines": lines,
        "customerDetails": {"fullName": null, "companyName": null, "taxId": null, "streetAndNumber": null, "streetAdditional": null, "city": null, "region": null, "postalCode": null, "country": "NL", "email": email},
        "discounts": discounts,
        "links": {
            "self": link(format!("{}/v1/orders/{order_id}", state.base_url)),
            "customer": link(format!("{}/v1/customers/{customer_id}", state.base_url)),
            "customerInvoice": {"href": format!("{}/hosted/invoice/{order_id}", state.base_url), "type": "text/html"},
        },
    })
}

fn update_subscription(
    state: &mut State,
    id: &str,
    body: &Value,
    testmode: bool,
    pending: &mut Pending,
) -> Result<Outcome, Outcome> {
    let plan = match body["subscriptionPlanId"].as_str() {
        Some(plan_id) => Some(
            find(state, plan_id, "subscription_plan", testmode)
                .map_err(|_| invalid("subscriptionPlanId", "The selected subscription plan is invalid."))?
                .clone(),
        ),
        None => None,
    };
    if let Some(quantity) = body.get("quantity")
        && quantity.as_u64().is_none_or(|q| q < 1)
    {
        return Err(invalid("quantity", "The quantity must be at least 1."));
    }
    let subscription = find(state, id, "subscription", testmode)?;
    if subscription["status"] == "canceled" {
        return Err(error(422, "A canceled subscription cannot be updated."));
    }
    let quantity = body.get("quantity").cloned().unwrap_or(subscription["quantity"].clone());
    let plan = plan.unwrap_or_else(|| json!({"id": subscription["subscriptionPlanId"], "name": subscription["name"], "description": subscription["description"], "basePrice": subscription["basePrice"], "interval": subscription["interval"], "intervalCount": subscription["intervalCount"]}));
    if body["applyImmediately"].as_bool().unwrap_or(false) {
        subscription["subscriptionPlanId"] = plan["id"].clone();
        subscription["name"] = plan["name"].clone();
        subscription["description"] = plan["description"].clone();
        subscription["basePrice"] = plan["basePrice"].clone();
        subscription["quantity"] = quantity;
        subscription["scheduledUpdate"] = Value::Null;
        pending.push(("subscription.updated".into(), "subscription".into(), id.into(), testmode, subscription.clone()));
    } else {
        subscription["scheduledUpdate"] = json!({
            "subscriptionPlanId": plan["id"], "name": plan["name"], "description": plan["description"],
            "basePrice": plan["basePrice"], "quantity": quantity, "interval": plan["interval"],
            "intervalCount": plan["intervalCount"], "effectiveAt": subscription["nextRenewalAt"],
        });
        pending.push((
            "subscription.update_scheduled".into(),
            "subscription".into(),
            id.into(),
            testmode,
            subscription.clone(),
        ));
    }
    Ok((200, subscription.clone()))
}

fn renew(state: &mut State, id: &str, body: &Value, testmode: bool, pending: &mut Pending) -> Result<Outcome, Outcome> {
    if !testmode {
        return Err(error(403, "Test helpers need a test key."));
    }
    let subscription = find(state, id, "subscription", testmode)?.clone();
    if subscription["status"] != "active" {
        return Err(error(422, "Only an active subscription can be renewed."));
    }
    let customer_id = subscription["customerId"].as_str().unwrap().to_owned();
    let email = state.resources[&customer_id]["email"].as_str().unwrap_or_default().to_owned();
    let quantity = subscription["quantity"].as_i64().unwrap_or(1);
    let subtotal = cents(&subscription["basePrice"]) * quantity;
    let tax = vat(subtotal);
    let line = json!({
        "id": new_id("order_line"), "resource": "order_line", "description": subscription["name"], "quantity": quantity,
        "basePrice": subscription["basePrice"], "total": money(subtotal + tax), "subtotal": money(subtotal),
        "taxes": tax_summary(tax), "discounts": [], "productType": "subscription", "productId": subscription["subscriptionPlanId"],
        "relatedResources": {"subscriptionId": id},
    });
    let order_id = new_id("order");
    let mut order = new_order(state, &order_id, &customer_id, &email, testmode, vec![line], None);
    if body["paymentStatus"] == "failed" {
        order["status"] = json!("pending");
        order["invoiceNumber"] = Value::Null;
        pending.push(("order.payment_failed".into(), "order".into(), order_id.clone(), testmode, order.clone()));
    } else {
        pending.push(("order.paid".into(), "order".into(), order_id.clone(), testmode, order.clone()));
    }
    state.resources.insert(order_id, order);
    let subscription = find(state, id, "subscription", testmode)?;
    subscription["renewedAt"] = json!(now());
    Ok((200, subscription.clone()))
}

fn full_refund(
    state: &mut State,
    order_id: &str,
    body: &Value,
    testmode: bool,
    pending: &mut Pending,
) -> Result<Outcome, Outcome> {
    let order = find(state, order_id, "order", testmode)?;
    let refundable = cents(&order["refundableSubtotal"]);
    if order["status"] != "paid" || refundable <= 0 {
        return Err(error(422, "Nothing on this order can be refunded."));
    }
    order["reversedSubtotal"] = money(cents(&order["reversedSubtotal"]) + refundable);
    order["refundableSubtotal"] = money(0);
    let customer_id = order["customerId"].clone();
    let lines: Vec<Value> = order["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| json!({"id": new_id("refund_line"), "resource": "refund_line", "description": l["description"], "quantity": l["quantity"], "basePrice": l["basePrice"], "total": money(-cents(&l["total"])), "subtotal": money(-cents(&l["subtotal"])), "taxes": tax_summary(-(cents(&l["total"]) - cents(&l["subtotal"]))), "originalOrderLineId": l["id"], "productType": l["productType"], "productId": l["productId"]}))
        .collect();
    let id = new_id("refund");
    let refund = json!({
        "id": id, "resource": "refund", "orderId": null, "metadata": body.get("metadata").cloned().unwrap_or(json!([])),
        "customerId": customer_id, "testmode": testmode, "createdAt": now(), "status": "refunded",
        "originalOrderId": order_id, "total": money(-(refundable + vat(refundable))), "subtotal": money(-refundable),
        "taxSummary": tax_summary(-vat(refundable)), "lines": lines,
        "links": {"self": link(format!("{}/v1/refunds/{id}", state.base_url)), "originalOrder": link(format!("{}/v1/orders/{order_id}", state.base_url)), "order": null, "customerInvoice": null},
    });
    state.resources.insert(id.clone(), refund.clone());
    pending.push(("refund.completed".into(), "refund".into(), id, testmode, refund.clone()));
    Ok((201, refund))
}
