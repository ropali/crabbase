# Authentication

Crabbase includes JWT authentication per collection. Any collection created with
type `auth` becomes login-capable, and the built-in `_superusers` collection is
used for admin access.

## Quick overview

- Create an **auth collection** (e.g. `users`) → you can immediately create user
  records and call `/api/auth/users/login`.
- New auth collections are private: **set `create_rule` to `""` if you want
  public signup**, or create users yourself as an admin.
- Users must be **verified** before they can log in. There is no verification API
  yet; mark users as `verified` from the dashboard/API as an admin.
- Send the returned `accessToken` as `Authorization: Bearer <token>` on API
  requests. Refresh it with the `refreshToken` before/after it expires.

---

## Auth collections

Create an `auth` collection from the dashboard (**Create Collection** → type
**Auth**) or via the API:

```sh
curl -X POST http://localhost:8989/api/collections \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{
    "name": "users",
    "collection_type": "auth",
    "columns": [
      { "name": "name", "data_type": "PlainText" }
    ],
    "create_rule": ""
  }'
```

`create_rule: ""` allows public signup. Omit/leave it unset for admin-only user
creation.

Auth collections automatically get these system-managed fields:

| Field | Meaning |
|---|---|
| `email` | Login identifier (unique) |
| `password` | Automatically bcrypt-hashed; never returned by the API |
| `token_key` | Per-user secret mixed into token signing; generated automatically |
| `verified` | Must be `true` to log in |
| `emailVisibility` | Whether other users can see this email in API responses |

The `verified` and `token_key` fields are server-managed for non-admin callers:
public signup cannot self-verify or choose its own token key.

## Registering users

### Via the admin dashboard

Open the auth collection and use **Create record**. Enter an email, password,
and any custom fields, then toggle **Verified** on.

### Via the API

As an admin (or publicly when `create_rule` is `""`):

```sh
curl -X POST http://localhost:8989/api/collections/users/records \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"data": {"email": "jane@example.com", "password": "secret123", "name": "Jane", "verified": true}}'
```

- Passwords are hashed before storage and never returned.
- For public signup, omit the `Authorization` header and omit `verified`; the
  account starts unverified.
- There is no email-verification endpoint yet; an admin must mark the user
  verified before first login.
- The `allowPublicUserRegistration` app setting is not enforced yet — public
  signup is controlled by the auth collection's `create_rule`.

## Logging in

```sh
curl -X POST http://localhost:8989/api/auth/users/login \
  -H 'Content-Type: application/json' \
  -d '{"email": "jane@example.com", "password": "secret123"}'
```

Response:

```json
{
  "tokens": {
    "accessToken": "eyJ...",
    "refreshToken": "eyJ..."
  }
}
```

Use the access token on requests:

```sh
curl http://localhost:8989/api/auth/profile \
  -H "Authorization: Bearer <accessToken>"
```

```json
{ "id": "5f0c...", "email": "jane@example.com" }
```

Login errors:

| Status | Meaning |
|---|---|
| `401` | Unknown email or wrong password |
| `403` | User is not verified yet |

Access tokens default to 1 hour (auth collections created through the API get a
5-day duration setting). Refresh tokens last 7 days.

## Refreshing tokens

Refresh tokens rotate with reuse detection: each refresh returns a new
`accessToken` + `refreshToken` and invalidates the old refresh token. Reusing an
old rotated token revokes the whole session family (a short grace window allows
concurrent refreshes).

```sh
curl -X POST http://localhost:8989/api/auth/users/auth-refresh \
  -H "Authorization: Bearer <accessToken>" \
  -H 'Content-Type: application/json' \
  -d '{"refreshToken": "<refreshToken>"}'
```

Response: a new `{ "tokens": { "accessToken", "refreshToken" } }`.

## Logging out

Revokes the refresh-token family for that session:

```sh
curl -X POST http://localhost:8989/api/auth/users/logout \
  -H 'Content-Type: application/json' \
  -d '{"email": "jane@example.com", "refreshToken": "<refreshToken>"}'
```

## Password reset (email OTP)

Requires SMTP to be configured first — see [Settings & email](settings-email.md).

1. Request a reset code (emailed, 6 digits, valid 5 minutes):

   ```sh
   curl -X POST http://localhost:8989/api/auth/users/forget-password \
     -H 'Content-Type: application/json' \
     -d '{"email": "jane@example.com"}'
   ```

2. Submit the code and new password:

   ```sh
   curl -X POST http://localhost:8989/api/auth/users/reset-password \
     -H 'Content-Type: application/json' \
     -d '{"email": "jane@example.com", "otp": 123456, "new_pwd": "new-secret"}'
   ```

Reset emails use editable templates (`{{otp}}`, `{{name}}`, `{{app_name}}`,
`{{link}}`, …) — see [Settings & email](settings-email.md#email-templates).

## File tokens

For downloads in browser tags (`<img>`, `<a>`, etc.) where custom headers are not
possible, exchange your access token for a file token valid for 180 seconds:

```sh
curl -X POST http://localhost:8989/api/files/token \
  -H "Authorization: Bearer <accessToken>"
```

Pass the returned token as `?token=...` on file URLs. File tokens only unlock
file downloads; they cannot call other API endpoints. See
[Files & uploads → Protected files](files-and-uploads.md#protected-files).

## Superusers (admin access)

- The `_superusers` collection is built in.
- Accounts are created at startup from `[[initial_users]]` in `crabbase.toml`;
  existing emails are not overwritten later.
- Log in through the same endpoint:

  ```sh
  curl -X POST http://localhost:8989/api/auth/_superusers/login \
    -H 'Content-Type: application/json' \
    -d '{"email":"admin@crabbase.local", "password":"..."}'
  ```

- Superuser tokens bypass collection rules and are required for collection
  management, settings, backups, crons, jobs, logs, and the realtime wildcard
  stream.
- The dashboard logs in through the same endpoint.

## Security notes

- Passwords are stored with bcrypt.
- Tokens are signed JWTs tied to the user's `token_key`; changing a user's
  `token_key` invalidates their existing tokens.
- Refresh tokens are stored hashed with expiry tracking.
- Use HTTPS in production. Change the default superuser password and review the
  security notes in [Getting started](getting-started.md#production-checklist),
  [Realtime](realtime.md#production-deployment-checklist), and
  [Logging](logging.md#production-checklist).
