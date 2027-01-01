# Settings & email

Runtime settings live in the database, so changes take effect immediately
without editing files or restarting. You can manage them from the admin
dashboard or through the REST API below.

| Where in the dashboard | What it controls |
|---|---|
| **Settings → General** | App name, public URL, contact email, registration flag |
| **Settings → Mail** | SMTP server and sender identity |
| **Settings → Email Templates** | Password-reset and registration emails (with preview) |
| **Settings → File storage** | Local disk or S3-compatible upload backend |
| **Settings → Backups / Crons** | Scheduled backups and jobs — see [Backups & cron jobs](backups-and-jobs.md) |

The REST examples in this guide use a **superuser** bearer token:

```sh
TOKEN=$(curl -s -X POST http://localhost:8989/api/auth/_superusers/login \
  -H 'Content-Type: application/json' \
  -d '{"email":"admin@crabbase.local","password":"admin123"}' \
  | jq -r .tokens.accessToken)
```

All `/api/settings/*` endpoints require a superuser token.

## Endpoints

| Method | Path | Description |
|---|---|---|
| `GET` / `POST` | `/api/settings/mail` | SMTP / sender settings |
| `GET` / `POST` | `/api/settings/app` | App name, URL, contact email, registration flag |
| `GET` / `POST` | `/api/settings/email-templates` | Password-reset + registration templates |
| `GET` / `POST` | `/api/settings/storage` | Local disk / S3 file storage settings |
| `GET` / `POST` | `/api/settings/backups` | Backup settings (see [Backups & cron jobs](backups-and-jobs.md#backup-settings)) |
| `GET` / `POST` | `/api/settings/jobs` | Job runtime settings (see [Backups & cron jobs](backups-and-jobs.md#job-runtime-settings)) |

`POST` endpoints return a small confirmation object such as
`{"details": "Email settings saved"}`.

---

## Mail settings

Configure this first if you want password-reset emails to work.

```sh
curl http://localhost:8989/api/settings/mail -H "Authorization: Bearer $TOKEN"
```

Example response:

```json
{
  "senderName": "My App",
  "senderAddress": "no-reply@example.com",
  "smtpHost": "smtp.example.com",
  "smtpPort": 587,
  "smtpUsername": "no-reply@example.com",
  "smtpPassword": "secret"
}
```

Save with `POST` using the same shape:

```sh
curl -X POST http://localhost:8989/api/settings/mail \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{
    "senderName": "My App",
    "senderAddress": "no-reply@example.com",
    "smtpHost": "smtp.example.com",
    "smtpPort": 587,
    "smtpUsername": "no-reply@example.com",
    "smtpPassword": "secret"
  }'
```

- Port **465** uses implicit TLS; other ports use STARTTLS.
- SMTP TLS uses rustls with the bundled Mozilla root store; OS-installed CA
  certificates (for example `/etc/ssl/certs`) are not read and no OpenSSL
  system libraries are required.
- To trust a private or self-signed SMTP CA, set
  `SSL_CERT_FILE=/path/to/ca-bundle.pem` in the environment before starting
  Crabbase. The PEM file may contain one or more CA certificates. An invalid
  file is logged and ignored, falling back to the public root store.
- Saved settings apply immediately; no restart is needed.

## App settings

```sh
curl http://localhost:8989/api/settings/app -H "Authorization: Bearer $TOKEN"
```

Returns `204 No Content` if nothing has been saved yet. Otherwise:

```json
{
  "appName": "Crabbase",
  "appUrl": "http://localhost:9898",
  "contactEmail": "admin@crabbase.local",
  "allowPublicUserRegistration": false
}
```

- `appUrl` is used to build links in emails.
- `allowPublicUserRegistration` is stored but **not enforced yet**; to allow
  public signup, set `create_rule = ""` on the auth collection instead.

Save with `POST /api/settings/app` using the same JSON shape.

## Email templates

Two editable templates are available:

- `passwordReset` — sent by the forgot-password flow
- `userRegistration` — reserved for a future verification/registration flow

```sh
curl http://localhost:8989/api/settings/email-templates \
  -H "Authorization: Bearer $TOKEN"
```

Each template has HTML and plain-text versions. Placeholders use
`{{variable}}` syntax and are filled when the email is sent:

| Variable | Meaning |
|---|---|
| `{{name}}` | Recipient name or email |
| `{{email}}` | Recipient email address |
| `{{otp}}` | One-time reset code |
| `{{link}}` | Action link built from `appUrl` |
| `{{app_name}}` | App name from app settings |
| `{{app_url}}` | App URL from app settings |

Example snippet:

```html
<p>Hi {{name}},</p>
<p>Your reset code is <strong>{{otp}}</strong>. It expires in 5 minutes.</p>
<p><a href="{{link}}">Reset your password</a></p>
```

To update templates, `GET` the full payload, edit the HTML/plain-text fields,
and `POST` the full payload back to `/api/settings/email-templates`.

## File storage settings

File storage has its own guide with request bodies and S3 configuration:
[Files & uploads → Storage configuration](files-and-uploads.md#storage-configuration).

- `GET /api/settings/storage` returns `404` until storage settings have been
  saved; when unset, uploads go to `./uploads`.
