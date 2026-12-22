---
title: Server — Docker and HTTPS
description: Run Midnight PDM on a Windows home server using Docker Desktop and Caddy
---

This setup uses Linux containers on Windows and Caddy for HTTPS on your LAN. Caddy creates a private certificate authority. Each client must trust its root certificate. The PDM server's HTTP port is published only on the host's loopback interface.

## 1. Prepare Windows

Install [Docker Desktop for Windows](https://docs.docker.com/desktop/setup/install/windows-install/) with the WSL 2 backend. Enable hardware virtualization in BIOS/UEFI if needed. In an administrator PowerShell window, install WSL if it is missing.

```powershell
wsl --install
```

Restart if prompted, start Docker Desktop, and check that Linux containers are running.

```powershell
docker version
docker compose version
```

Give the mini PC a DHCP reservation in your router. Choose a LAN hostname such as `pdm.home.arpa` that resolves to its reserved IP on every client. Configure this in your router's local DNS or in each client's hosts file. On Windows the hosts file is `C:\Windows\System32\drivers\etc\hosts` and requires administrator rights to edit. For example, add `192.168.1.50 pdm.home.arpa`, substituting the actual IP.

## 2. Configure and start

Copy or clone the repository onto the mini PC. In PowerShell, enter its `deploy` folder. Generate a random admin token and save it in a password manager. Create a file named `.env` in `deploy` using a text editor with the following entries, replacing both placeholders with strong unique secrets. Keep this file private and outside version control. The password enables web login on first start and must be at least eight characters.

```dotenv
PDM_HOST=pdm.home.arpa
PDM_ADMIN_TOKEN=replace-with-random-token
PDM_ADMIN_PASSWORD=replace-with-unique-password
```

One way to generate a token in PowerShell is `[Convert]::ToHexString([System.Security.Cryptography.RandomNumberGenerator]::GetBytes(32))` in PowerShell 7. On older Windows PowerShell, use a password manager's random generator.

```powershell
docker compose -f docker-compose.yml -f docker-compose.https.yml up -d --build
docker compose -f docker-compose.yml -f docker-compose.https.yml ps
docker compose -f docker-compose.yml -f docker-compose.https.yml logs --tail 80
```

The first build downloads dependencies and may take a while. Allow inbound TCP 443 and 80 on the Windows **Private** network profile if Windows Firewall prompts. Port 80 redirects to HTTPS. Do not forward these ports from your internet router for this LAN setup.

## 3. Trust the HTTPS certificate

After Caddy starts, copy its public root certificate from the container. Run these commands from `deploy`.

```powershell
$caddyId = docker compose -f docker-compose.yml -f docker-compose.https.yml ps -q caddy
docker cp "${caddyId}:/data/caddy/pki/authorities/local/root.crt" .\pdm-root.crt
```

On each Windows client, verify that this certificate came from your server over a trusted channel. Then import it into the current user's trusted root store. You can also copy the public certificate securely to other clients and install it in their trusted CA store. Some applications use their own trust stores and may need separate configuration.

```powershell
certutil -user -addstore Root .\pdm-root.crt
```

Open `https://pdm.home.arpa/ui` and sign in as `admin` with the password from `.env`. Use `https://pdm.home.arpa` as the server address in Midnight PDM clients. If a client rejects the certificate, check hostname resolution, system time and the client's trust store. Keep Caddy's data volume intact to retain the CA. Never distribute its private keys.

## 4. Operate and back up

Compose stores the database and blobs in `pdm_data` and snapshots in `pdm_backups`. These named volumes live in Docker's storage. They survive container replacement. For protection against disk failure, copy verified backups to an independent drive and test restoration using the [backup guide](../storage-backups.md). Protect the Docker volumes and `.env` as sensitive data. Never run `docker compose down -v` unless you intend to delete the volumes.

Enable Docker Desktop's start-on-sign-in option and Windows automatic startup as appropriate. Docker Desktop normally starts after a user signs in. For unattended startup before login, consider Linux with Docker Engine or a dedicated Linux VM. Disable sleep on the mini PC if it must remain available.

To update after pulling a new source revision, rebuild with the same `up -d --build` command. To stop the stack while preserving volumes, run the following.

```powershell
docker compose -f docker-compose.yml -f docker-compose.https.yml down
```

For remote access, use a private VPN and arrange DNS and certificate trust for VPN clients. Public HTTPS requires a public domain and a different Caddy configuration using public ACME certificates. See [Caddy's automatic HTTPS guide](https://caddyserver.com/docs/automatic-https). Review firewall and access controls before exposing the service publicly.
