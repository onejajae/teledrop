[한국어](README.ko.md) | [English](README.md)

# teledrop
Private file sharing platform for self-hosted servers.

## About

Upload a file on a personal device and retrieve it on another computer without signing in there. Files uploaded from the web or Shortcuts start **private**. Open the file details to choose an easy-to-type URL and share it with or without a file password. Anyone who can view the file can also read its description.

Owner sign-in uses a browser session cookie. The session lasts 15 minutes from the time the server sends authenticated response headers. Uploads renew it after saving. Downloads and range requests renew it when the transfer starts. Signing out invalidates all cookies for that login and leaves other devices signed in. Downloads already in progress can finish. To resume a private download after expiry, sign in again.

## Upgrading from Python

**Back up the old installation first.** Stop writes to the Python server and keep the SQLite database and stored files together. The Rust server uses the `Drops` table. It does not automatically convert the Python `content` table, so pointing it at the old database can show an empty list. Start with a separate directory, upload the files you need and verify the new links and access settings.

The container port changed from `8000` to `8080` and the default share path moved from `/teledrop/share` to `/app/share`. Owner credentials are required. Automation uses an API key and `POST /api/upload`.

## Installation

### 1. Prerequisites

* Docker

### 2. Hash User Password

1. Generate an Argon2id hash using the image's `hash-password` command.

```bash
docker run --rm -it ghcr.io/onejajae/teledrop:latest hash-password
```

Enter the password twice with hidden input. The command prints the hash and exits without requiring server settings or volumes.

> **Warning:** Replace every `$` with `$$` when writing the hash directly in `compose.yml`.
>
> ```yaml
> WEB_PASSWORD: '$$argon2id$$v=19$$m=65536,t=3,p=1$$<salt>$$<hash>'
> ```
>
> This is a format example; use your complete generated hash. With `docker run --env`, keep single `$` characters and enclose the value in single quotes.

2. `WEB_USERNAME` and `WEB_PASSWORD` are required. The server refuses to start without them. Usernames are case-sensitive.

### 3. Run teledrop

* Configure `compose.yml` (Recommended)

```yaml
services:
  teledrop:
    image: ghcr.io/onejajae/teledrop:latest
    container_name: teledrop
    restart: unless-stopped
    ports:
      - 80:8080/tcp
    volumes:
      - <YOUR_SHARE_DIRECTORY_OR_DOCKER_VOLUME>:/app/share
    environment:
      - TZ=Asia/Seoul
      - WEB_USERNAME=<YOUR_LOGIN_USERNAME>
      - WEB_PASSWORD=<YOUR_HASHED_LOGIN_PASSWORD>  # Use $$ instead of $ in compose.yml
      - SHARE_DIRECTORY=/app/share
```

```bash
docker compose up -d
```

* Run in the command line

```bash
docker run --detach \
   --name teledrop \
   -p 80:8080 \
   --env WEB_USERNAME='<YOUR_LOGIN_USERNAME>' \
   --env WEB_PASSWORD='<YOUR_HASHED_LOGIN_PASSWORD>' \
   --env SHARE_DIRECTORY='/app/share' \
   --restart unless-stopped \
   --volume '<YOUR_SHARE_DIRECTORY_OR_DOCKER_VOLUME>:/app/share' \
   ghcr.io/onejajae/teledrop:latest
```

### 4. Options

* Running behind a reverse proxy

> Add this entry to the existing environment variable list in `compose.yml` to use the original request scheme for share URLs and secure cookies and the client IP in error logs.
>
> ```yaml
> environment:
>   - TELEDROP_FORWARDED_HEADERS=true
> ```
>
> Disabled by default. When enabled, it trusts the rightmost values in `X-Forwarded-Proto` and `X-Forwarded-For` from all proxies. Make the application reachable only through your proxy, and configure the proxy to set forwarded headers correctly.

* Enabling API uploads

> Configure an authentication key to use API uploads.
>
> ```yaml
> environment:
>   - TELEDROP_API_KEY=<YOUR_API_KEY>
> ```
>
> Send the same key in the `X-API-Key` header of `/api/upload` requests. If unset, API uploads return 401; web uploads remain available.

* Setting an upload size limit

> Web and API uploads have no application size limit by default. To set a limit, specify a positive integer in bytes. This example sets a 1 GiB limit.
>
> ```yaml
> environment:
>   - MAX_UPLOAD_BYTES=1073741824
> ```
>
> The limit applies to both the file and the entire multipart body, so the effective file size limit is smaller. Existing settings still apply. To remove the limit, omit `MAX_UPLOAD_BYTES`. An empty value or `0` prevents startup. Check your reverse proxy limits and available storage as well.

* Automating password hash generation

> `--stdin` reads the first input line without confirmation and outputs only the hash. Do not pass passwords as command-line arguments.
>
> ```bash
> docker run --rm -i ghcr.io/onejajae/teledrop:latest hash-password --stdin < /path/to/password.txt
> ```
>
> After configuring Compose, use `docker compose run --rm --no-deps teledrop hash-password` for interactive hidden input as well.

Apply environment variable changes by recreating the container with `docker compose up -d`.

## Build Docker image

Build an image from the current source:

```bash
docker build -t teledrop:local .
docker run --rm -it teledrop:local hash-password
```

Replace the image name in the run examples with `teledrop:local`.

## Run the Rust server locally

Install rustup, Node.js 24 and a C compiler, then run these commands from the repository root. The password command prompts twice and prints the Argon2id hash.

```sh
npm --prefix ui ci
cargo build --locked --release
export WEB_USERNAME=owner
export WEB_PASSWORD="$(target/release/teledrop hash-password)"
SHARE_DIRECTORY=.local/share TELEDROP_DATABASE=.local/share/database.db \
  TELEDROP_LISTEN=127.0.0.1:8080 target/release/teledrop
```

Open `http://127.0.0.1:8080`.

### Storage and listening address

- Set `TELEDROP_DATABASE` to the SQLite file path. It defaults to `share/database.db` relative to the working directory, or `/app/share/database.db` in the container. Changing `SHARE_DIRECTORY` alone leaves the database path unchanged.
- When `TELEDROP_DATABASE` is unset, the server also accepts `ConnectionStrings__DefaultConnection`. Supported options are the file path (`Data Source`), `Mode` and `Cache`. The default mode, `ReadWriteCreate`, allows creation. `ReadWrite` requires an existing file. Startup requires writes and fails for `ReadOnly` or unsupported options.
- If your database already has a `Drops` table, keep it paired with its share directory. The container user `1654:1654` needs write access to both paths.
- The server listens on `0.0.0.0:8080` by default. Set `TELEDROP_LISTEN` to change the address. A command-line argument such as `--urls http://127.0.0.1:8080` takes precedence. Separate multiple HTTP URLs with semicolons. Terminate HTTPS at the reverse proxy.

[Product design and ADRs](docs/DESIGN.md) · [Development and testing](docs/testing.md)
