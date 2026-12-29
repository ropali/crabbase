# Collections & records

A **collection** is a database table you define at runtime. Creating a collection
immediately gives you REST endpoints for creating, listing, updating, filtering,
expanding, and deleting its records — no backend code required.

You can manage everything from the admin dashboard (`crabbase admin`,
`http://localhost:9898`) or through the REST API below. The dashboard calls the
same endpoints; use whichever fits your workflow.

> **All `curl` examples need an admin token.** Get one with:

```sh
TOKEN=$(curl -s -X POST http://localhost:8989/api/auth/_superusers/login \
  -H 'Content-Type: application/json' \
  -d '{"email":"admin@crabbase.local","password":"admin123"}' \
  | jq -r .tokens.accessToken)
```

The dashboard equivalent of every task in this guide is available in the UI:
**Create Collection** drawer, collection **Edit Schema** drawer, and the
collection's data page.

---

## Endpoints

Collection management endpoints require a **superuser** token. Record endpoints
enforce your collection's access rules (see [API rules](#api-rules)).

| Method | Path | Who | Description |
|---|---|---|---|
| `GET` | `/api/collections?page=1&per_page=20` | admin | List collections |
| `POST` | `/api/collections` | admin | Create collection (creates its table) |
| `GET` | `/api/collections/{name}` | admin | Get a collection |
| `PATCH` | `/api/collections/{name}` | admin | Update schema, rename, or change rules |
| `DELETE` | `/api/collections/{name}` | admin | Delete collection **and all its data** |
| `POST` | `/api/collections/{name}/truncate` | admin | Delete all records in the collection |
| `GET` | `/api/collections/{name}/records` | rules | List/search records |
| `POST` | `/api/collections/{name}/records` | rules | Create a record |
| `GET` | `/api/collections/{name}/records/{id}` | rules | Get one record |
| `PATCH` | `/api/collections/{name}/records/{id}` | rules | Update a record |
| `DELETE` | `/api/collections/{name}/records/{id}` | rules | Delete a record |

**Record query parameters**

| Param | Example | Description |
|---|---|---|
| `page` | `page=2` | Page number (default 1) |
| `per_page` | `per_page=20` | Page size, 1–100 (default 20) |
| `filter` | `filter=status='active'` | Dynamic filter expression (see [Filtering](#filtering-records)) |
| `sort` | `sort=-created` | Sort by field; prefix `-` for descending, `+` for ascending |
| `fields` | `fields=id,title` | Return only selected columns |
| `expand` | `expand=author` | Inline related records (see [Relations](#relations--expand)) |

---

## Creating a collection

```sh
curl -X POST http://localhost:8989/api/collections \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{
    "name": "products",
    "collection_type": "base",
    "columns": [
      { "name": "title",  "data_type": "PlainText", "required": true, "index": true },
      { "name": "body",   "data_type": "RichText" },
      { "name": "price",  "data_type": "Number",    "min": 0 },
      { "name": "active", "data_type": "Bool" },
      { "name": "status", "data_type": "Select" }
    ],
    "list_rule": "",
    "view_rule": "",
    "create_rule": ""
  }'
```

- Collection names must start with a letter/underscore and contain only ASCII
  letters, digits, and underscores (`[A-Za-z_][A-Za-z0-9_]*`).
- Rules left out are admin-only. Set `""` (empty string) to make an operation
  public. See [API rules](#api-rules).
- To add a relation, the target collection must already exist:

  ```json
  { "name": "category", "data_type": "Relation", "related_to": "categories" }
  ```

### Field types

| `data_type` | Stored as | Notes |
|---|---|---|
| `PlainText` | `TEXT` | Default text type |
| `RichText` | `TEXT` | Long-form content |
| `Number` | `BIGINT` | Integer |
| `Bool` | `BOOLEAN` | `true` / `false` |
| `Email` | `TEXT` | Email string |
| `Url` | `TEXT` | URL string |
| `Datetime` | `TIMESTAMPTZ` | Returned as RFC 3339 |
| `Date` | `DATE` | Returned as `YYYY-MM-DD` |
| `AutoDatetime` | `TIMESTAMPTZ DEFAULT now()` | Set automatically on insert (`"autodate"` or `"autodatetime"`) |
| `File` | `TEXT` | Stores a file id/key from `/api/collections/{name}/records/upload`; see [Files & uploads](files-and-uploads.md) |
| `Relation` | `UUID` reference | Requires `"related_to": "<collection>"` |
| `Select` | `TEXT` | One of allowed values |
| `Json` | `TEXT` | JSON data |
| `GeoPoint` | `TEXT` | Canonical `"latitude,longitude"` string; latitude in -90..90, longitude in -180..180. Blank optional values become `null`. (Placeholder, not a real geometry type yet.) |

Type names are case-insensitive; common legacy aliases like `text`, `editor`,
`int`, `integer`, `bool`, `boolean`, `autodate`, and `datetime` are accepted.

### Column options

| Option | Default | Meaning |
|---|---|---|
| `required` | `false` | Field must be present and non-null |
| `index` | `false` | Create a database index for faster filters/sorts |
| `hidden` | `false` | Never returned in API responses |
| `min` / `max` | — | Min/max value constraints; for `File`, file count |
| `pattern` | — | Regex validation (for `File`: filename regex) |
| `max_size` / `mime_types` | — | `File` columns only: max bytes and allowed content types |
| `related_to` | — | Target collection for `Relation` columns |

Every collection automatically has `id` (UUID), `created`, and `updated`. These
names are reserved and cannot be declared as custom fields.

### Collection types

- `base` — regular data collection
- `auth` — supports login and user accounts; see [Authentication](authentication.md)
- `view` — reserved for future use

---

## Updating a collection

`PATCH /api/collections/{name}` changes fields, renames the collection, or
updates rules. It applies changes to the live table immediately.

```sh
curl -X PATCH http://localhost:8989/api/collections/products \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{
    "columns": [
      { "name": "title", "data_type": "PlainText" },
      { "name": "sku",   "data_type": "PlainText", "index": true }
    ],
    "list_rule": "",
    "view_rule": ""
  }'
```

> **Warning:** Schema changes are applied immediately. Dropping a field
> permanently discards its data.

You can also omit `columns` to update only rules:

```sh
curl -X PATCH http://localhost:8989/api/collections/products \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{ "list_rule": "", "view_rule": "" }'
```

---

## Working with records

Record payloads use a `data` envelope. `id`, `created`, and `updated` are
system-managed and always returned. Every other key must match a declared field;
unknown fields or attempts to write `id`/`created`/`updated` return `400`.

### Create

```sh
curl -X POST http://localhost:8989/api/collections/products/records \
  -H 'Content-Type: application/json' \
  -d '{"data": {"title": "Widget", "price": 999, "active": true}}'
```

Response:

```json
{
  "id": "5f0c8a6e-...",
  "data": { "title": "Widget", "price": 999, "active": true },
  "created": "2026-08-25T10:00:00Z",
  "updated": "2026-08-25T10:00:00Z"
}
```

### List and filter

```sh
# Default: page 1, 20 per page
curl 'http://localhost:8989/api/collections/products/records?page=1&per_page=20'

# Filter and sort
curl -G 'http://localhost:8989/api/collections/products/records' \
  --data-urlencode "filter=active = true && price < 1500" \
  --data-urlencode "sort=-price"

# Return only selected fields
curl 'http://localhost:8989/api/collections/products/records?fields=id,title,price'
```

List response shape:

```json
{
  "items": [ /* records */ ],
  "total": 42,
  "page": 1,
  "per_page": 20,
  "perPage": 20
}
```

### Get, update, delete

```sh
# Get one
curl http://localhost:8989/api/collections/products/records/<id>

# Update (send only the fields you want to change)
curl -X PATCH http://localhost:8989/api/collections/products/records/<id> \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"data": {"price": 1299}}'

# Delete
curl -X DELETE http://localhost:8989/api/collections/products/records/<id> \
  -H "Authorization: Bearer $TOKEN"
```

Non-admin callers need a token if the collection's rules require one. An update
or delete blocked by a rule responds `404` (so existence is not leaked).

---

## Files on records

Use a `File` column to attach files to a record. The short version:

```sh
# 1. Upload bytes (the multipart field name is the File column name, e.g. "cover")
curl -X POST http://localhost:8989/api/collections/articles/records/upload \
  -H "Authorization: Bearer $TOKEN" \
  -F 'cover=@photo.png;type=image/png'
# -> {"files":[{"id":"e97669ba-...", ...}]}

# 2. Save the returned id in the record
curl -X POST http://localhost:8989/api/collections/articles/records \
  -H 'Content-Type: application/json' \
  -d '{"data":{"title":"My Article","cover":"e97669ba-..."}}'

# 3. Download (public collections) or use a file token for protected ones
curl http://localhost:8989/api/files/e97669ba-...
```

Uploading only stores the bytes; you must attach the returned `id` to a record.
Replacing or deleting a file field cleans up the old file automatically.

Full details — file column constraints, multi-file fields, protected downloads,
file tokens, large uploads, and storage backends — are in
[Files & uploads](files-and-uploads.md).

---

## Filtering records

Pass an expression in `?filter=` on the list endpoint. It is parsed safely and
combined with the collection's `list_rule`.

```sh
# Exact match
curl -G 'http://localhost:8989/api/collections/posts/records' \
  --data-urlencode "filter=status = 'published'"

# Case-insensitive contains
curl -G 'http://localhost:8989/api/collections/products/records' \
  --data-urlencode "filter=title ~ 'pocket'"

# Negated contains
curl -G 'http://localhost:8989/api/collections/users/records' \
  --data-urlencode "filter=email !~ 'spam'"

# Range + grouping
curl -G 'http://localhost:8989/api/collections/tickets/records' \
  --data-urlencode "filter=(title ~ 'urgent' || priority = 'high') && status != 'resolved'"

# NULL checks
curl -G 'http://localhost:8989/api/collections/tasks/records' \
  --data-urlencode "filter=assigned_to != null"
```

### Operators

| Operator | Meaning | Example |
|---|---|---|
| `=` / `!=` | Equality / inequality | `status = 'active'` |
| `>` / `>=` / `<` / `<=` | Comparisons | `price < 50` |
| `~` | Case-insensitive contains | `title ~ 'rust'` |
| `!~` | Case-insensitive does not contain | `email !~ 'spam'` |
| `&&` / `&` | AND | `active = true && price > 0` |
| `\|\|` / `\|` | OR | `role = 'admin' \|\| role = 'editor'` |
| `(...)` | Grouping | `(a = 1 \|\| b = 2) && c = 3` |
| `= null` / `!= null` | IS NULL / IS NOT NULL | `deleted_at = null` |

- **Strings:** single or double quotes (`'text'`, `"text"`); escape with `\'` / `\"`.
- **Numbers:** integers, decimals, signed values (`42`, `3.14`, `-5`).
- **Booleans:** `true` / `false` (case-insensitive).
- **Dates:** RFC 3339 strings, e.g. `'2024-01-01'` or `'2024-01-01T12:00:00Z'`.
- **Context variables:**
  - `@request.auth.<field>` — current authenticated user's record fields
  - `@request.query.<param>` — value from the current request's query string

### GeoPoint fields

GeoPoint columns store and return canonical `"latitude,longitude"` strings
(e.g. `"37.7749,-122.4194"`). Inputs are validated and normalized on write:
whitespace is trimmed and numbers are canonicalized (`" 37.0 , -122.50 "` is
stored as `"37,-122.5"`).

- `=` / `!=` compare canonical coordinates; string literals in filters are
  normalized the same way, so `location = ' 37.0 , -122.50 '` matches
  `"37,-122.5"`.
- `<`, `<=`, `>`, `>=` and `?sort=location` compare numerically by latitude,
  then longitude (not lexicographically as text).
- `~` / `!~` do case-insensitive substring matching on the stored text.
- Optional blank values (`""` or `null`) are stored as `null`; invalid
  coordinates or out-of-range values return `400`.
- Spatial queries (radius/bounding box) are not supported yet without a
  geometry extension.

### Access control and filters

- Non-admin requests: your `filter` is applied **together with** the collection's
  `list_rule`, so it can narrow results but cannot bypass the rule.
- If `list_rule` is unset (admin-only), non-admin list requests return `403`.
- Superusers bypass `list_rule`.

### JavaScript example

```js
async function fetchProducts({ search = "", minPrice = 0, page = 1 } = {}) {
  const filters = [];
  if (search) filters.push(`title ~ '${search.replace(/'/g, "\\'")}'`);
  if (minPrice > 0) filters.push(`price >= ${minPrice}`);

  const params = new URLSearchParams({ page: String(page), per_page: "20" });
  if (filters.length) params.set("filter", filters.join(" && "));

  const res = await fetch(`/api/collections/products/records?${params}`);
  if (!res.ok) throw new Error(await res.text());
  return res.json();
}
```

In the admin dashboard, the collection data page has a filter bar that accepts
the same expressions and shows inline syntax errors.

---

## Relations & expand

A `Relation` field stores the `id` of a record in another collection. Use
`?expand=field` to include the related record(s) in the same response instead
of making extra requests.

```sh
# Expand one relation
curl 'http://localhost:8989/api/collections/books/records?expand=author'

# Expand several relations
curl 'http://localhost:8989/api/collections/books/records?expand=author,category'

# Also works on a single record
curl 'http://localhost:8989/api/collections/books/records/<id>?expand=author'
```

When a relation value is `null` or omitted, `expand` is omitted from the record.
Example response for one expanded `author`:

```json
{
  "id": "book-id",
  "data": {
    "title": "1984",
    "author": "author-id"
  },
  "expand": {
    "author": {
      "id": "author-id",
      "data": { "name": "George Orwell" },
      "created": "2026-09-09T14:30:00Z",
      "updated": "2026-09-09T14:30:00Z"
    }
  },
  "created": "2026-09-09T14:30:00Z",
  "updated": "2026-09-09T14:30:00Z"
}
```

For multi-value relation fields, `expand.<field>` is an array.

**Permissions**

- Expanded records are filtered through the target collection's `view_rule`.
  If the caller cannot view a related record, it is silently omitted from
  `expand`.
- `hidden` fields on the target collection are removed before embedding.
- If the target collection has `view_rule` unset (admin-only), non-admins will
  not see expanded records from it.

### Fetch example

```js
const res = await fetch(
  "/api/collections/books/records?expand=author&per_page=20"
);
const { items } = await res.json();

for (const book of items) {
  const authorName = book.expand?.author?.data?.name ?? "Unknown";
  console.log(book.data.title, "by", authorName);
}
```

---

## API rules

Each collection has five rule strings: `list_rule`, `view_rule`, `create_rule`,
`update_rule`, and `delete_rule`. They control who can perform each operation.
Rules use the same expression language as filters.

| Rule | Applied to | Notes |
|---|---|---|
| `list_rule` | Listing records (`GET .../records`) | Combined with client `?filter` |
| `view_rule` | Getting one record, relation `expand`, file downloads | Also controls realtime record visibility |
| `create_rule` | Creating records and uploading files | Can reference `@request.data.*` |
| `update_rule` | Updating a record | Evaluated with the existing row and incoming `@request.data.*` |
| `delete_rule` | Deleting a record | |

**Rule values**

| Value | Meaning |
|---|---|
| unset / `null` | Admin-only (superusers only) |
| `""` (empty string) | Public — any caller, including anonymous |
| expression | Evaluated for the authenticated caller |

**Available variables**

- `@request.auth.<field>` — field from the authenticated user's record (empty
  for anonymous callers)
- `@request.query.<param>` — query-string parameter
- `@request.data.<field>` — incoming record payload (in `create_rule` and
  `update_rule`)
- Record fields by name, e.g. `owner = @request.auth.id`

**Examples**

```text
owner = @request.auth.id
status = 'active'
(owner = @request.auth.id) && status != 'archived'
title ~ @request.query.search
@request.data.status = 'draft'
```

Set rules when creating a collection or with `PATCH /api/collections/{name}`:

```sh
curl -X PATCH http://localhost:8989/api/collections/tasks \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{ "list_rule": "owner = @request.auth.id && done = false" }'
```

All five rule types are enforced, including expressions on `update_rule`.
Superusers bypass all rules.

---

## Common errors

| Status | Likely cause |
|---|---|
| `400` | Unknown field, reserved field (`id`/`created`/`updated`), failed validation, or invalid filter/rule expression |
| `401` | Missing or invalid bearer token |
| `403` | Rule rejects the operation (e.g. unset/admin-only rule for non-admin) |
| `404` | Record/collection does not exist, or an update/delete was blocked by a rule |
| `409` | Duplicate unique value (e.g. collection name or auth email) |

## Related docs

- [Authentication](authentication.md) — auth collections, tokens, superusers
- [Files & uploads](files-and-uploads.md) — uploads, attachments, file tokens, storage
- [Realtime (SSE)](realtime.md) — subscribe to live record changes
- [Getting started](getting-started.md) — local setup and configuration
