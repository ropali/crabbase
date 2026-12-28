# Realtime (SSE)

Crabbase can push record changes to your app over Server-Sent Events (SSE). Open
one stream per client, subscribe to one or more collections (or single records),
and receive `INSERT`, `UPDATE`, and `DELETE` events as they are committed.

Realtime is available on both `serve` (`:8989`) and `admin` (`:9898`) under
`/api/realtime`.

---

## Quick start

```sh
# 1. Get an access token
TOKEN=$(curl -s -X POST http://localhost:8989/api/auth/_superusers/login \
  -H 'Content-Type: application/json' \
  -d '{"email":"admin@crabbase.local","password":"admin123"}' \
  | jq -r .tokens.accessToken)

# 2. Open a stream to the `notes` collection
curl -N -H "Authorization: Bearer $TOKEN" \
  "http://localhost:8989/api/realtime?topics=notes"

# 3. In another terminal, create a record
curl -X POST http://localhost:8989/api/collections/notes/records \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"data":{"title":"hello"}}'
```

The stream prints:

```text
event: change
id: 1
data: {"topic":"notes","collection":"notes","op":"INSERT","seq":1,"committed_at":"...","record":{"id":"...","created":"...","updated":"...","title":"hello"}}
```

### Browser `EventSource`

`EventSource` cannot set an `Authorization` header, so pass the token as `token`
in the URL query string:

```js
const es = new EventSource(
  `http://localhost:8989/api/realtime?topics=notes&token=${encodeURIComponent(token)}`
);

es.addEventListener("change", (e) => {
  const change = JSON.parse(e.data);
  console.log(change.op, change.record, "cursor:", e.lastEventId);
});

es.addEventListener("resync", (e) => {
  const notice = JSON.parse(e.data);
  console.warn("refetch required:", notice.reason);
  // Re-fetch data with REST, then reconnect if needed.
});

es.addEventListener("warning", (e) => {
  console.warn("stream warning:", JSON.parse(e.data));
});
```

> Prefer HTTPS and short-lived tokens when using `?token=`, because URLs can end
> up in server/proxy logs.

---

## Endpoints

| Method | Path | Auth | Description |
|---|---|---|---|
| `GET` | `/api/realtime` | optional | Open an SSE stream |
| `GET` | `/api/realtime/stats` | public | Current connection count for this server |

### `/api/realtime`

| Query param | Example | Description |
|---|---|---|
| `topics` | `notes` | Collection-wide subscription |
| | `notes:42` | One record only |
| | `notes,orders:42` | Multiple topics on one stream |
| | omitted / empty | Wildcard `*` (all collections) — **admin only** |
| `select` | `select=id,title` | Shared projection applied to every topic on the stream |
| `token` | `token=<jwt>` | Token for clients that cannot set headers (browser `EventSource`) |

Header auth is also supported: `Authorization: Bearer <token>`.

**Topics**

- A topic is a collection name, optionally followed by `:<record-id>`.
- Accepted collection names: letters, digits, underscores.
- Record ids: up to 128 chars, no `:`.
- Up to 50 topics per stream.
- Empty/omitted `topics` means `*`, which requires an admin token.

**Projection (`select`)**

- One projection applies to every topic on the stream.
- `select=id,title` keeps only those columns in `record` / `old_record`.
- System columns (`id`, `created`, `updated`) are allowed.
- Hidden columns and auth secrets (`password`, `token_key`, `tokenKey`) are
  rejected; the topic is skipped with a `warning`.
- If `select` is omitted, the full sanitized record is sent. Hidden fields and
  auth secrets are never included.

### `/api/realtime/stats`

```json
{ "connections": 12, "max_connections": 10000 }
```

Reports currently open streams and the configured connection limit for the
server handling the request. With multiple servers, values are per server.

---

## Authentication and permissions

- **Anonymous access is allowed** for collections whose read/list rules allow
  public access (`list_rule = ""`).
- Send a normal auth token (`Authorization: Bearer` or `?token=`). File,
  refresh, and verification tokens are rejected with `401`.
- The user must be verified. Superusers can subscribe to everything, including
  the wildcard topic.
- Collection subscriptions follow the collection's `list_rule`:
  - no rule set → admin only
  - empty rule (`""`) → public
  - expression rule → evaluated per event
- Record-scoped subscriptions (`notes:42`) also require the record to exist and
  be visible to the caller when connecting, and the collection must allow
  listing.
- `select` cannot be used to read hidden columns; those requests are rejected.

> The token is verified when the stream connects. If the token expires or the
> user is revoked while connected, the stream stays open until the client
> disconnects. Reconnect periodically (or on token refresh) if this matters.

---

## Event format

Each SSE frame has an `event:` name and JSON in `data:`.

### `change`

Sent when a record is created, updated, or deleted.

```text
event: change
id: 42
data: {
  "topic": "notes",
  "collection": "notes",
  "op": "INSERT",
  "seq": 42,
  "committed_at": "2026-01-01T12:00:00Z",
  "record": { "id": "…", "created": "…", "updated": "…", "title": "hello" }
}
```

| Field | Meaning |
|---|---|
| `topic` | The subscribed topic that matched (`notes`, `notes:42`, or `*`) |
| `collection` | Collection name |
| `op` | `INSERT`, `UPDATE`, or `DELETE` |
| `seq` | Monotonic event id; same value as the SSE `id:` field |
| `committed_at` | Change timestamp (RFC 3339) |
| `record` | New row (or deleted row for `DELETE`); omitted when not available |
| `old_record` | Previous row on `UPDATE` / `DELETE`; omitted when not available |

Notes for clients:

- On `DELETE`, both `record` and `old_record` contain the deleted row.
- If one stream subscribes to both `notes` and `notes:42`, a change to record
  42 produces a frame for each matching topic.
- Treat delivery as **at-least-once**. Use `seq`/`id` to deduplicate if your
  handler isn’t idempotent.

### `resync`

The server is telling you it cannot guarantee a complete event stream. Refetch
the relevant data with the REST API and reconnect as needed.

```text
event: resync
data: {"reason":"cursor_too_old","oldest_available":100,"action":"refetch_and_reconnect"}
```

| `reason` | Extra fields | Meaning |
|---|---|---|
| `cursor_too_old` | `oldest_available` | Your saved cursor is outside the retained event window, or is from the future |
| `replay_too_large` | `count` | Too many missed events to replay |
| `lagged` | `count` | The client fell too far behind |
| `slow_consumer` | `count` | The client’s queue filled and the stream will close |
| `collection_truncated` | `count` | A collection was truncated via `/api/collections/{name}/truncate`; refetch that collection |

All resync frames include `"action": "refetch_and_reconnect"`.

### `warning`

Non-fatal subscription issue; other valid topics on the same stream keep
working.

```text
event: warning
data: {"code":"forbidden","topic":"secret"}
```

| `code` | Meaning |
|---|---|
| `forbidden` | Topic is admin-only, not visible, or record not found |
| `rule_failed` | Invalid `select` (unknown/hidden column) or rule issue; `topic` may include details |
| `http_1_1_multiplexing` | More than one topic over HTTP/1.1; advisory (use HTTP/2 or multiplex wisely) |

### Keepalive

A comment keepalive is sent periodically (default every 15s). Clients and
proxies should ignore comment lines; browsers handle them automatically.

---

## Reconnecting and replaying missed events

The server exposes a cursor in each `change` frame’s SSE `id:` field (also
`seq` in the JSON).

- **With `Last-Event-ID: <cursor>`**: events after that cursor are replayed in
  order before new live events.
- **Without `Last-Event-ID`**: the stream starts from now; history is not
  replayed.
- Replay is capped (1000 events) and limited by the retention window (default 3
  days). Limits exceeded produce a `resync` frame.
- Up to 1000 missed events can be replayed; larger gaps or expired cursors get
  `resync` and should trigger a REST refetch.

### Browser reconnect behavior

Browser `EventSource` automatically sends `Last-Event-ID` on its own
reconnects (same `EventSource` instance), and `message`/event handlers can read
`e.lastEventId`.

If your app closes and recreates `EventSource` (including after a page reload),
save `e.lastEventId` yourself. Because `new EventSource(url)` cannot set custom
headers, use one of:

- an `EventSource` polyfill/library that supports headers, or
- a `fetch`-based streaming client that sends `Last-Event-ID` manually.

```sh
# Resume from cursor 42
curl -N -H "Authorization: Bearer $TOKEN" \
  -H "Last-Event-ID: 42" \
  "http://localhost:8989/api/realtime?topics=notes"
```

---

## Configuration

Add a `[realtime]` section to `crabbase.toml`. All fields are optional; defaults
are shown.

```toml
[realtime]
enabled = true              # false stops API writes from publishing realtime events
max_connections = 10000     # max concurrent streams per server
broadcast_capacity = 1024   # internal buffering limit (higher = tolerates larger bursts before resync)
max_queue_depth = 256       # per-client buffering limit (higher = tolerates slower clients before resync)
heartbeat_secs = 15         # keepalive interval
retention_days = 3          # how long missed events remain available for replay
```

- Every value must be greater than 0.
- When `max_connections` is reached, new streams receive `409 Conflict` with
  `message: "too_many_connections"`.
- Changing these values requires restarting the server.

---

## Production deployment checklist

### Proxies and load balancers

- Disable response buffering for `/api/realtime` (nginx: `proxy_buffering off;`
  `gzip off;` `proxy_cache off;`). Responses already send
  `X-Accel-Buffering: no`.
- Set proxy/load-balancer idle timeouts **longer than** `heartbeat_secs`
  (e.g. 60s+).
- Prefer **HTTP/2** to clients. Browsers cap HTTP/1.1 SSE connections at about
  6 per origin; HTTP/2 avoids that. You can also multiplex multiple topics on
  one stream.
- SSE connections are long-lived and stay on the server that accepted them;
  reconnect logic should be robust to a server going away.
- For cross-origin browser use, allow `Authorization`, `Content-Type`, `Accept`,
  `Cache-Control`, and `Last-Event-ID` request headers. Crabbase’s built-in CORS
  layer allows these when an origin allowlist is configured. If you also
  configure CORS at a proxy, mirror that list.

### Capacity and limits

- `max_connections` is a per-server admission limit, not a guarantee of free
  resources. Each open stream consumes a file descriptor, memory, and a bit of
  CPU per delivered event.
- Make sure OS/container file-descriptor limits (`ulimit -n`, systemd
  `LimitNOFILE`) are above your expected connection count plus database/proxy
  connections. A common starting point is 1,000–2,000 streams per server before
  load testing further and scaling horizontally.
- With many connections, lower `max_queue_depth` (e.g. 32–64) to reduce memory
  used by slow clients; clients will get `resync` if they fall behind.
- Rule expressions that depend on request-specific values (for example
  `@request.query.*`) require a database check per event per subscriber. Keep
  authorization rules simple on busy collections, and prefer record-scoped
  topics where possible.
- Monitor `/api/realtime/stats` and reconnects/resync rates.

### Reliability and consistency

- Delivery is **at-least-once**; duplicates can occur after reconnects/replay.
  Deduplicate by `seq`/`id`, and make handlers idempotent.
- A `resync` means your incremental stream may have gaps: fetch authoritative
  data from REST, then resume.
- The 1000-event replay limit and `retention_days` mean offline clients can’t
  replay indefinitely. Long disconnects should trigger a full REST refresh.
- Under heavy concurrent writes, events may occasionally be observed out of
  write order. If strict ordering/completeness matters, reconcile with REST
  reads instead of relying only on the stream.

### Security

- Use HTTPS; avoid long-lived tokens in query strings because URLs can be
  logged.
- Admin/superuser tokens can subscribe to the wildcard stream (all
  collections). Treat them accordingly.
- Change the default/seeded admin credentials and token secrets before exposing
  the server.
- Realtime streams are not included in the request audit logs; add proxy/app
  logging if you need an audit trail of subscriptions.

### Multiple servers

- You can run several `serve`/`admin` instances against the same database.
  Clients can connect to any instance; replay with `Last-Event-ID` works across
  instances because event cursors are shared through the database.
- `/api/realtime/stats` reports only the instance you call; aggregate elsewhere
  if you need a cluster-wide number.

---

## Quick troubleshooting

| Symptom | Likely cause |
|---|---|
| `401 UNAUTHORIZED` | Missing/invalid token, or token is not an auth token |
| `warning` `forbidden` with no changes | Collection is admin-only, record not visible, or wildcard used without admin token |
| `warning` `rule_failed` | `select` contains unknown/hidden/auth-secret column |
| Connected but no events | Filter/rule denies you, no changes happened, or you expected history without `Last-Event-ID` |
| `resync` `cursor_too_old` / `replay_too_large` | Too old/large a gap; refetch data via REST |
| Connection drops every ~30–60s | Proxy/load-balancer idle timeout shorter than heartbeat; raise timeout |
| `http_1_1_multiplexing` warning | Multiple topics on HTTP/1.1; advisory only — use HTTP/2 or fewer streams |

---

## Related docs

- [Collections & records](collections-and-records.md) — collection rules and CRUD endpoints
- [Authentication](authentication.md) — auth collections, tokens, superusers
- [Getting started](getting-started.md) — local setup and configuration
