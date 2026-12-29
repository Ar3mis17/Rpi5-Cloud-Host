# Former versions

Nothing in here is built, installed or served. It is kept to compare against and to go back
to if necessary. The [README](../README.md) describes the version that is in use.

| Directory | What it was |
| --- | --- |
| `backend-fastapi/` | API in Python with FastAPI, SQLAlchemy and Alembic |
| `frontend-nextjs/` | Browser app with Next.js |
| `infra/caddy-setup.sh` | First attempt at a Caddy setup, for a configuration that Caddy does not accept |
| `scripts/harden-production.sh`, `scripts/ar3mis-harden.service` | Changes to the security settings of the Raspberry Pi |

## The API does not run as it is here

It cannot have been the version that ran on the Raspberry Pi, because it fails as soon as it is
used:

- `User.shares` in `app/models` is ambiguous, so SQLAlchemy raises `AmbiguousForeignKeysError` with the first query.
- `alembic/env.py` cannot be imported, so there is no way to create the tables with it.
- All routes have the prefix twice: `/api/v1/api/v1/…`.
- The second folder cannot be created, because every folder gets the storage key `folder`, which has to be unique.
- Deleting a file fails, because `datetime` is not imported.

Its database schema, `alembic/versions/0001_initial.py`, is supported: the new version recognizes
it and converts it without losing data. See "Upgrade from the FastAPI version" in the README.

## Do not run the hardening script

`harden-production.sh` changes the whole computer, not just this project. Among other things it

- denies all incoming connections except SSH, HTTP and HTTPS, which **blocks DNS requests to Pi-hole** on port 53,
- sets `net.ipv4.ip_forward = 0`, which **cuts Docker containers off from the network**, and `accept_ra = 0`, which can cost the computer its IPv6 address,
- replaces `/etc/docker/daemon.json` and restarts Docker, together with all containers of other projects,
- allows SSH only for a user named `ar3mis` and only with a key,
- bans everybody who gets ten answers with the status 401, 403 or 429 within a minute, which normal use of the app can cause.

`ar3mis-harden.service` never starts by itself, because its `[Install]` section is missing. But if somebody
ran the script or started the service, all these changes are still there. Look at each of these files and
decide:

| File | What to know |
| --- | --- |
| `/etc/sysctl.d/99-ar3mis-hardening.conf` | Delete at least the line `net.ipv4.ip_forward = 0`. Docker switches forwarding on again whenever it starts. But if something loads these settings later, for example `sysctl --system`, all containers are offline until Docker is restarted. |
| `/etc/ssh/sshd_config.d/99-ar3mis-hardening.conf` | Decides who can sign in with SSH, and how. |
| `/etc/docker/daemon.json` | Applies to the containers of all projects. |
| `/etc/fail2ban/jail.d/ar3mis.conf` | The part `[ar3mis-api]` does nothing: it searches the journal of systemd, but Caddy writes to a file. The API itself limits how often somebody may try to sign in. |
| `/etc/logrotate.d/ar3mis-cloud` | Harmless. After the first night, the latest entries are in `/var/log/caddy/access.log.1`, and `access.log` stays empty until Caddy starts again. |
| `/etc/modprobe.d/ar3mis-filesystems.conf` | Blocks some file systems, for example SquashFS. |

The rules of the firewall:

```bash
sudo ufw status
```

If port 53 is not in there, only the Raspberry Pi itself can use Pi-hole. This allows it for the usual
addresses of home networks again:

```bash
sudo ufw allow from 192.168.0.0/16 to any port 53
```
