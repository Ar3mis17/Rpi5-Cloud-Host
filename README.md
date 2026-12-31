# Ar3mis Cloud

Cloud storage on your own Raspberry Pi 5. You sign in with a browser, organize files in folders,
upload and download files of any size, and share single files with one person or with everybody
who has the link. The files stay on your own disk.

```text
Browser ── HTTPS ──► Caddy ──┬── /api, /health ──► API ──┬──► PostgreSQL
                             │                           └──► files on the SSD
                             └── everything else ──► the app, from Vercel or from the same disk
```

| Directory | What it is |
| --- | --- |
| `backend/` | API server in Rust (Axum, SQLx) and the commands for administration |
| `frontend/` | Browser app in Rust (Leptos, compiled to WebAssembly with Trunk) |
| `shared/` | Types, addresses and validation rules that both of them use |
| `compose.yaml`, `caddy/`, `scripts/` | Installation on the Raspberry Pi |
| `compose.local.yaml`, `docker/` | Local stack for trying it out, and the images |
| `tests/e2e/` | Tests with a real browser |
| `docs/actions.md` | Every action a user can take, with its request, its effect and its test |
| `legacy/`, `docs/history/` | The former FastAPI and Next.js versions, and old notes. Not in use |

**Contents:**
[Try it out](#try-it-out) ·
[Development](#development) ·
[Tests](#tests) ·
[Install on the Raspberry Pi](#install-on-the-raspberry-pi) ·
[Accounts](#accounts) ·
[Install the app on your devices](#install-the-app-on-your-devices) ·
[Update and roll back](#update-and-roll-back) ·
[Back up and restore](#back-up-and-restore) ·
[Upgrade from the FastAPI version](#upgrade-from-the-fastapi-version) ·
[Troubleshooting](#troubleshooting)

## Try it out

You need Docker with Compose, on Linux, macOS or Windows, and 5 GB of free memory for the first
build. Nothing else has to be installed. Do not do this on a Raspberry Pi with 4 GB: other services
there could run out of memory. [Install on the Raspberry Pi](#install-on-the-raspberry-pi) needs less.
`--depth 1` leaves out the history, which contains several hundred megabytes of old build results.

```bash
git clone --depth 1 https://github.com/Ar3mis17/Rpi5-Cloud-Host.git ar3mis-cloud
```

```bash
cd ar3mis-cloud
```

```bash
docker compose -f compose.local.yaml up --build
```

The first build compiles everything and takes about ten minutes. Then open
<http://localhost:8080> and create an account. Emails are not sent, but shown at
<http://localhost:8025>. This stack has containers, ports and volumes of its own and touches
nothing of a real installation.

Stop it with Ctrl+C. Your test data is still there the next time, unless you delete it:

```bash
docker compose -f compose.local.yaml down --volumes
```

## Development

You need [Rust](https://rustup.rs), which installs the version in `rust-toolchain.toml` by
itself, Docker for the database, and Trunk:

```bash
cargo install --locked trunk@0.22.3
```

Start a database that only exists while you work, and the API:

```bash
docker run --rm --detach --name ar3mis-dev-db --publish 127.0.0.1:5432:5432 \
  --env POSTGRES_USER=dev --env POSTGRES_PASSWORD=dev --env POSTGRES_DB=dev postgres:17-bookworm
```

```bash
AR3MIS_DATABASE_URL=postgresql://dev:dev@127.0.0.1:5432/dev \
AR3MIS_STORAGE_ROOT=$(mktemp -d) \
AR3MIS_JWT_SECRET=only-for-development-and-known-to-everyone \
AR3MIS_PUBLIC_BASE_URL=http://localhost:8080 \
AR3MIS_SESSION_COOKIE_SECURE=false \
AR3MIS_REGISTRATION_ENABLED=true \
cargo run --package backend -- serve
```

In a second terminal, start the app. It is compiled again after every change:

```bash
cd frontend && trunk serve --open
```

Good to know:

- **Queries are checked when the code is compiled**, against `.sqlx/` and not against a database.
  After changing a query or a migration, run `scripts/sqlx-prepare.sh` and commit the result.
- **Two addresses of a database:** `DATABASE_URL` is only for that script and other SQLx tools.
  The server reads `AR3MIS_DATABASE_URL` or the `POSTGRES_` variables.
- **Migrations** are in `backend/migrations`. The server applies new ones when it starts. Never edit
  one that has been released, add another one.

## Tests

None of them needs or touches the settings, data or containers of an installation. They create
what they need, with other names and ports, and remove it afterwards.

| Command | What it checks | Needs |
| --- | --- | --- |
| `scripts/test.sh` | Configuration files, formatting, Clippy, unit tests, the API with a real database and real files | Rust, Docker |
| `npm test` in `tests/e2e` | The app in a real browser (Chromium), at desktop and phone size, with interrupted uploads and restarts | Node 22 or newer, Docker |
| `npm run test:engines` in `tests/e2e` | The same without the restarts in Firefox and in WebKit, the engine of Safari | Node 22 or newer, Docker |
| `npm run test:production` in `tests/e2e` | The instructions below: installation, HTTPS through Caddy, outage, backup, restore, upgrade from FastAPI | Node 22 or newer, Docker |

Once before the first browser test:

```bash
cd tests/e2e && npm ci && npx playwright install chromium
```

For `test:engines`, also the other two. This installs system packages and asks for your password:

```bash
cd tests/e2e && npx playwright install --with-deps firefox webkit
```

The quickest check that files survive everything, a smoke test of one minute after the images
are built: it interrupts an upload, restarts the servers, continues, and compares the download
byte for byte.

```bash
cd tests/e2e && npx playwright test --project=restarts
```

`.github/workflows/ci.yml` runs all of this for every pull request, the production tests also on
ARM64, the architecture of the Raspberry Pi.

## Install on the Raspberry Pi

If the FastAPI version is running there, read
[Upgrade from the FastAPI version](#upgrade-from-the-fastapi-version) first.

You need a 64-bit system, Docker with Compose 2.24.4 or newer, `git`, `rsync`,
[Caddy](https://caddyserver.com/docs/install) 2.8.4 or newer, and an SSD.

### 1. Check the SSD

```bash
findmnt /mnt/cloud
```

```bash
findmnt --fstab /mnt/cloud
```

Both must print a line: the disk is mounted, and will be mounted after a restart. **If not, stop
here.** Everything would end up on the SD card. Nothing in this repository formats or partitions a
disk. A line for `/etc/fstab`, with the UUID that `lsblk --fs` shows, looks like this:

```text
UUID=your-uuid  /mnt/cloud  ext4  defaults,noatime,nofail  0  2
```

Let Docker wait for the disk when the Raspberry Pi starts. This changes nothing now and restarts
nothing:

```bash
sudo mkdir -p /etc/systemd/system/docker.service.d
```

```bash
printf '[Unit]\nWants=mnt-cloud.mount\nAfter=mnt-cloud.mount\n' | sudo tee /etc/systemd/system/docker.service.d/ar3mis-cloud.conf
```

```bash
sudo systemctl daemon-reload
```

For a **new** installation, create the directories. The user 1000 is the first one on a
Raspberry Pi. If yours is another one, see `AR3MIS_UID` in `compose.yaml`.

```bash
sudo mkdir -p /mnt/cloud/ar3mis-cloud/postgres /mnt/cloud/ar3mis-cloud/files
```

```bash
sudo chown 1000:1000 /mnt/cloud/ar3mis-cloud/files
```

```bash
sudo install -d -m 700 /mnt/cloud/backups
```

### 2. Get the code and fill in the settings

```bash
sudo install -d -o "$USER" -g "$USER" /opt/ar3mis-cloud
```

```bash
git clone --depth 1 https://github.com/Ar3mis17/Rpi5-Cloud-Host.git /opt/ar3mis-cloud
```

```bash
cd /opt/ar3mis-cloud
```

```bash
cp --no-clobber backend/.env.example backend/.env && chmod 600 backend/.env
```

Fill in the first part of `backend/.env`. Everything else has sensible defaults and is explained
there. For `POSTGRES_PASSWORD` and `AR3MIS_JWT_SECRET`, run this twice:

```bash
openssl rand -hex 32
```

There are three files with settings. None of them is in Git, and none may ever be:

| File | For | Template |
| --- | --- | --- |
| `backend/.env` | The server: passwords, address, email, limits | `backend/.env.example` |
| `.env` | Docker: owner of the files, directory, port, version. Only for other values than the usual ones | Comment in `compose.yaml` |
| `/etc/caddy/ar3mis.env` | Caddy: address, certificate, where the app comes from | `caddy/config/ar3mis.env.example` |

### 3. Check, build and start

This only looks, and says what is missing or wrong:

```bash
scripts/preflight.sh
```

```bash
docker compose build
```

Compiling takes about seven minutes on a Raspberry Pi 5, and two for a later update. It uses two
compilers at a time, so that 2 GB of free memory are enough. `free -h` shows them as available. Then
start it and wait until it is healthy:

```bash
docker compose up --detach --wait
```

```bash
curl http://127.0.0.1:8000/health
```

Create your account. This asks for a password:

```bash
docker compose run --rm api create-user --username YOUR_NAME --email you@example.com
```

### 4. Put the app on Vercel

Skip this if the app should come from the Raspberry Pi, see below.

In the settings of the Vercel project, under *Build and Deployment*, set **Root Directory** to
`frontend` and leave **Include files outside the root directory** switched on. Everything else is in
`frontend/vercel.json`. A build takes ten to twenty minutes, because it compiles two tools that the
project needs. It takes only a few if Vercel still has them from an earlier build.

The Raspberry Pi has to be able to read the app without signing in to Vercel:

```bash
curl --head https://your-project.vercel.app/
```

This must say `200`. If it says `401` or `302`, change **Deployment Protection** in the project, so
that it does not cover the production address, or use a custom domain of the project.

Vercel only has the app, without a server. So the app works under the address of your server, and
under `vercel.app` it only says that there is no server.

If the Vercel address is easier to remember, it can **lead to your server**. In the settings of the
Vercel project, under *Environment Variables*, add `AR3MIS_SERVER_URL` with the address of your server,
for example `https://pi.tail1234.ts.net:8443`. It takes effect with the next deployment. Everybody who
opens the Vercel address can then see that of your server.

<details>
<summary>The app from the Raspberry Pi instead, without Vercel</summary>

The app consists of files that are the same for every computer. So this also works on a faster one,
from where you copy the directory to the Raspberry Pi. On the Raspberry Pi itself, add
`--build-arg BUILD_JOBS=1` and make sure that `free -h` shows 2.5 GB as available: one of the tools
needs that much memory to be compiled, but only the first time.

```bash
rm -rf /tmp/ar3mis-app && docker build --file docker/web.Dockerfile --target files --output /tmp/ar3mis-app .
```

```bash
sudo mkdir -p /var/www/ar3mis-cloud
```

```bash
sudo rsync --recursive --delete --chmod=D755,F644 /tmp/ar3mis-app/ /var/www/ar3mis-cloud/
```

In the next step, set `AR3MIS_FRONTEND=local`.

</details>

### 5. Set up Caddy

The first run only creates `/etc/caddy/ar3mis.env`:

```bash
sudo caddy/config/install-system.sh
```

```bash
sudo nano /etc/caddy/ar3mis.env
```

The second one checks the configuration before it replaces anything, keeps the former files as
`*.before-*`, and starts Caddy as `caddy-pihole.service`. The `caddy.service` that comes with the
package is switched off, because only one of them can run. If Caddy does not start, everything is put
back as it was:

```bash
sudo caddy/config/install-system.sh
```

To check the configuration without changing anything:

```bash
sudo caddy validate --envfile /etc/caddy/ar3mis.env --config caddy/config/Caddyfile
```

**Which certificate?** With your email address in `AR3MIS_TLS`, Caddy gets one from Let's Encrypt.
For that, the name has to lead to your internet connection, and the ports 80 and 443 have to be
forwarded to the Raspberry Pi. That is impossible if your provider shares one IPv4 address between
several customers (CGNAT). At home, `AR3MIS_TLS=internal` works without any of that.

Pi-hole keeps answering on port 53. Caddy does not use it and also runs when Pi-hole does not.

**Other websites on port 80 or 443**, such as the admin page of Pi-hole, belong in files of their own
in `/etc/caddy/sites`. `install-system.sh` replaces the Caddyfile but never these. If the Caddyfile that
it finds is for other websites, they move there and stay available. This one shows Pi-hole, if it listens
on port 8080, to your own network under the address of the Raspberry Pi. It only fits together with a
tunnel, because Caddy needs port 80 itself otherwise:

```text
# /etc/caddy/sites/pihole.caddy
http://:80 {
	reverse_proxy 127.0.0.1:8080
}
```

<details>
<summary>Without port forwarding: Tailscale, only for your own devices or for everybody</summary>

This works behind CGNAT and needs neither a domain nor open ports.

First look at what Tailscale already publishes on the Raspberry Pi:

```bash
tailscale serve status
```

Every port leads to one app, and publishing another one there **replaces** it. These steps use the port
8443, so an app at the usual port 443 stays as it is. This shows the name of the Raspberry Pi and the
ports that Tailscale allows:

```bash
tailscale status --peers=false --json | grep -oE '"DNSName": "[^"]+|funnel-ports[^"]+' | sort -u
```

Set `AR3MIS_PUBLIC_BASE_URL` in `backend/.env` to that name with the port, but without the dot at the
end of the name, for example `https://pi.tail1234.ts.net:8443`. It takes effect with
`docker compose up --detach --wait`. In `/etc/caddy/ar3mis.env`, use these two instead of the address
and `AR3MIS_TLS`:

```text
AR3MIS_HTTPS=tunnel
AR3MIS_SITE_ADDRESS=http://:8090
```

In the file `.env` next to `compose.yaml`, tell the health check about it:

```text
AR3MIS_CADDY_ADDRESS=http://127.0.0.1:8090
```

Run `install-system.sh` as above. Then choose who can open the address. Each of these two commands
replaces the other one.

**Only your own devices.** Nobody else can even see the sign-in page. Install
[Tailscale](https://tailscale.com/download) on each device and sign in there with the same account as on
the Raspberry Pi. They normally connect to it directly. Links that you share only work on these devices,
too.

```bash
sudo tailscale serve --bg --https=8443 8090
```

**Everybody on the internet.** Your devices do not need Tailscale, but everybody can open the sign-in
page. Use a good password and leave `AR3MIS_REGISTRATION_ENABLED` off. The first time, Tailscale may show
a link where you have to allow this:

```bash
sudo tailscale funnel --bg --https=8443 8090
```

All data then takes a detour through servers of Tailscale. They cannot read it, but they
[limit the speed](https://tailscale.com/docs/features/tailscale-funnel). In a test with a Raspberry Pi 5
at home it was about 1 MB per second, so 1 GB would take a quarter of an hour.

`sudo tailscale serve --https=8443 off` ends both. Never use `tailscale serve reset` for it: that also
removes all other apps.

**The Raspberry Pi has to stay signed in to Tailscale.** Normally that ends after 180 days, and then
nobody can open the cloud any more. In the [list of your devices](https://login.tailscale.com/admin/machines),
open the menu of the Raspberry Pi and choose **Disable key expiry**.

Apps under the same name are not completely separate, because browsers send cookies to all ports of a
name. Somebody who has taken over one of them could get hold of sessions of the others. Only a name of
its own prevents that, for example a domain.

</details>

### 6. Backups and health checks

A backup every night, and a check every five minutes:

```bash
sudo scripts/install-services.sh
```

```bash
sudo systemctl start ar3mis-backup.service
```

Finally, check the whole way from the browser's side to the disk:

```bash
sudo scripts/health-check.sh
```

`sudo scripts/setup-monitoring.sh` adds Prometheus, Node Exporter and cAdvisor. They need several
hundred megabytes of memory and are optional. They only listen on the Raspberry Pi itself. To look at
them from your computer: `ssh -L 9090:127.0.0.1:9090 YOUR_USER@YOUR_RASPBERRY_PI`.

## Accounts

Only you can create accounts, unless you set `AR3MIS_REGISTRATION_ENABLED=true` in `backend/.env`.
All commands are run in `/opt/ar3mis-cloud`.

| What | Command |
| --- | --- |
| Create an account | `docker compose run --rm api create-user --username NAME --email ADDRESS` |
| Somebody forgot the password, and no mail server is set up | `docker compose run --rm api reset-link --email ADDRESS` |
| Change how much somebody can store | `docker compose run --rm api set-quota --email ADDRESS --quota-gb 200` |
| Compare the database with the disk | `docker compose run --rm api storage-audit --verify-checksums` |
| All commands | `docker compose run --rm api --help` |

A change in `backend/.env` takes effect with `docker compose up --detach --wait`.

## Install the app on your devices

Phones and computers can install the app from the address of your server. It then has its own icon and
window, and nobody has to remember the address. No app store is involved, and updates arrive on their
own. The only condition is HTTPS with a certificate that the device trusts.

| Device | How |
| --- | --- |
| Android, with Chrome or Samsung Internet | Open *Settings* in the app and choose **Install**. If there is no such button, the menu of the browser has *Install* or *Add to Home screen* |
| Windows, Linux or Mac, with Chrome or Edge | The same |
| iPhone or iPad | In Safari, tap *Share* and choose *Add to Home Screen* |
| Mac with Safari | In the menu *File*, choose *Add to Dock* |

On Android, the app is then also in the **Share** menu of other apps, for example the gallery. Shared
files wait in the app until you have opened the right folder and agreed to upload them there.

Whenever you return to the app, it looks for changes that you have made on other devices.

What it does not do:

- **Work without a connection.** It says that the server cannot be reached and offers to try again. No
  files are kept on the device.
- **Upload new photos on its own.** Websites cannot do that in the background.
- **Appear in the Share menu of an iPhone.** Use *Upload files* in the app there.

If you share something while the app is still uploading, the browser may ask whether you want to leave
the page. Stay, and share it again when the uploads are done.

## Update and roll back

First a backup and a second name for the running version:

```bash
cd /opt/ar3mis-cloud && sudo scripts/backup-all.sh
```

```bash
docker tag ar3mis-cloud-api:latest ar3mis-cloud-api:previous
```

```bash
git pull --ff-only
```

```bash
docker compose build && scripts/preflight.sh
```

```bash
docker compose up --detach --wait
```

These two only matter if something in `caddy/` or `scripts/` has changed, but never hurt:

```bash
sudo caddy/config/install-system.sh && sudo scripts/install-services.sh
```

```bash
sudo scripts/health-check.sh
```

**Back to the previous version:**

```bash
AR3MIS_API_TAG=previous docker compose up --detach --wait
```

If the update changed the tables of the database, the previous version refuses to start, says so,
and changes nothing. Then restore the backup from before the update, as described next.

## Back up and restore

`scripts/backup-all.sh` runs every night. It writes to `/mnt/cloud/backups`:

- `postgres/`: dumps of the database, kept for 30 days,
- `files/`: a directory for every day with all files, kept for 14 days. Unchanged files share their
  space, so only new ones need more.

**This is on the same disk as the files.** It helps after a mistake, not after a broken SSD. For a
real backup, write the directory of another disk into `/opt/ar3mis-cloud/.env`, for example
`AR3MIS_BACKUP_DIR=/mnt/backup/ar3mis`, create it, and run `sudo scripts/install-services.sh` again.
Also keep a copy of `backend/.env`. It is not part of the backup, because it contains passwords.

**To restore**, first into a new directory. The running version stays untouched, and every file is
compared with its checksum:

```bash
sudo scripts/restore.sh /mnt/cloud/ar3mis-restored
```

`scripts/restore.sh --help` shows how to choose an older backup. If the result is complete,
switch over:

```bash
docker compose down
```

```bash
sudo mv /mnt/cloud/ar3mis-cloud /mnt/cloud/ar3mis-cloud.before-restore
```

```bash
sudo mv /mnt/cloud/ar3mis-restored /mnt/cloud/ar3mis-cloud
```

```bash
docker compose up --detach --wait && sudo scripts/health-check.sh
```

Delete `ar3mis-cloud.before-restore` once you are sure that you do not need it any more.

## Upgrade from the FastAPI version

Accounts, passwords, folders, files and read-only shares are kept. Files stay where they are and are
not changed. Shares that allowed more than reading end, and are listed. Everybody has to sign in
again.

If a Vercel project builds this repository, it publishes the new app ten to twenty minutes after the
default branch changes. The new app does not work with the old API, so do the following steps right
after that.

### 1. Build the new version next to the old one

The old version keeps running. Its directory gets another name, with everything that you changed in
there, and its image a second one:

```bash
cd /opt && sudo mv ar3mis-cloud ar3mis-cloud.before-upgrade
```

```bash
docker tag ar3mis-cloud-api:latest ar3mis-cloud-api:before-upgrade
```

```bash
sudo install -d -o "$USER" -g "$USER" /opt/ar3mis-cloud
```

```bash
git clone --depth 1 https://github.com/Ar3mis17/Rpi5-Cloud-Host.git /opt/ar3mis-cloud && cd /opt/ar3mis-cloud
```

Of the old settings, only those that start with `POSTGRES_` still mean something. This takes them over
and adds the two that are new. Replace the address with the one of your server:

```bash
(umask 077 && { grep '^POSTGRES_' ../ar3mis-cloud.before-upgrade/backend/.env; echo "AR3MIS_JWT_SECRET=$(openssl rand -hex 32)"; echo AR3MIS_PUBLIC_BASE_URL=https://cloud.example.com; } > backend/.env)
```

```bash
scripts/preflight.sh
```

```bash
docker compose build
```

### 2. Convert the database

From here on, the platform is offline for some minutes.

```bash
docker compose stop
```

```bash
sudo cp --archive /mnt/cloud/ar3mis-cloud/postgres /mnt/cloud/ar3mis-cloud/postgres.before-upgrade
```

```bash
docker compose up --detach --wait db
```

This shows what would happen, compares every file with its checksum, lists files that are missing,
and **changes nothing**:

```bash
docker compose run --rm api upgrade-legacy --verify-checksums
```

If you agree with the result:

```bash
docker compose run --rm api upgrade-legacy --verify-checksums --apply
```

```bash
docker compose up --detach --wait
```

The conversion happens completely or not at all. The old tables stay in the database, in the
schema `legacy_fastapi`. A database that is neither empty nor one of the known versions is left
alone, with an explanation. If the old version had no accounts, create yours now with the command from
[Check, build and start](#3-check-build-and-start).

### 3. Everything around it

Continue with [Put the app on Vercel](#4-put-the-app-on-vercel) and the steps after it. Two things
that the old version may have left behind:

- `harden-production.sh` changed the firewall if somebody ran it, and since then other devices cannot use
  the DNS of Pi-hole anymore. [legacy/README.md](legacy/README.md) shows how to check and undo that.
- The old backups `files_*.tar.gz` stay until you delete them. `restore.sh --files` can read them.
  Old dumps of the database are deleted after 30 days, so copy one elsewhere if you want to keep it.

### Back to the FastAPI version

What was added after the upgrade is then missing.

```bash
cd /opt/ar3mis-cloud && docker compose down
```

```bash
sudo mv /mnt/cloud/ar3mis-cloud/postgres /mnt/cloud/ar3mis-cloud/postgres.after-upgrade
```

```bash
sudo mv /mnt/cloud/ar3mis-cloud/postgres.before-upgrade /mnt/cloud/ar3mis-cloud/postgres
```

```bash
sudo mv /opt/ar3mis-cloud /opt/ar3mis-cloud.after-upgrade && sudo mv /opt/ar3mis-cloud.before-upgrade /opt/ar3mis-cloud
```

```bash
docker tag ar3mis-cloud-api:before-upgrade ar3mis-cloud-api:latest
```

```bash
cd /opt/ar3mis-cloud && docker compose up --detach
```

If Caddy already has the new configuration, put the former one back as well. `ls /etc/caddy` shows the
date in its name:

```bash
sudo cp /etc/caddy/Caddyfile.before-DATE /etc/caddy/Caddyfile && sudo systemctl restart caddy-pihole
```

## Troubleshooting

Start with these two. They say what is wrong in most cases:

```bash
sudo scripts/health-check.sh
```

```bash
docker compose logs --tail 50 api
```

| What you see | Why, and what to do |
| --- | --- |
| `bind source path does not exist` | The SSD is not mounted. Check `findmnt /mnt/cloud`, then `sudo mount /mnt/cloud` and `docker compose up --detach --wait`. |
| The API stops right after the start | A setting is missing or wrong. The log names every one of them. |
| `the database refused the connection` | `POSTGRES_PASSWORD` was changed after the database had been created. Put the former one back. |
| `the storage directory … belongs to a different database` | The disk or the database was exchanged. If that is right, for example after restoring only one of them, run `docker compose run --rm api adopt-storage`. |
| Signing in works, but the next page asks for it again | The app was opened with `http://`. Browsers then do not keep secure cookies. Use `https://`. |
| "There is no Ar3mis Cloud server at this address" | The app was opened at its Vercel address. Use the address of your server, or let the Vercel address [lead there](#4-put-the-app-on-vercel). |
| The address only works on some devices | With `tailscale serve`, every device needs Tailscale. It has to be signed in to the same account and switched on. |
| `ERR_CONNECTION_CLOSED`, although Tailscale is switched on | The browser looks up the address by itself instead of asking Tailscale. Turn off *Use secure DNS* in its settings, for example at `brave://settings/security` or `chrome://settings/security`, and restart it. On Android, also turn off *Private DNS* in the network settings. |
| Vercel's own sign-in page appears | Deployment Protection, see [Put the app on Vercel](#4-put-the-app-on-vercel). |
| The browser warns about the certificate | With `AR3MIS_TLS=internal`, install `/var/caddy/pki/authorities/local/root.crt` on the device. With Let's Encrypt, `journalctl --unit caddy-pihole` says why there is no certificate. |
| Uploads are refused although the quota is not reached | At least `AR3MIS_STORAGE_MIN_FREE_MB` has to stay free on the disk. |
| Port 8000 is used by another program | Set `AR3MIS_API_PORT` in `.env`, and `AR3MIS_API_UPSTREAM` in `/etc/caddy/ar3mis.env`. |
| `preflight.sh` warns about memory limits | Add `cgroup_enable=memory` to the line in `/boot/firmware/cmdline.txt` and restart. |

Never use `docker system prune` or `docker volume prune` to fix something, because they also delete what
belongs to other projects.
