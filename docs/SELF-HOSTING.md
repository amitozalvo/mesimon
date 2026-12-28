# Host your own relay

[Remote Control](REMOTE-CONTROL.md) connects your phone to mesimon through a relay, a small
server both can reach. You can run that relay yourself. It is free and needs no license key.

It carries your boards sealed: it stores what your phone and your Mac send each other and
cannot read it. This setup is for phones and browsers. It does not connect an AI assistant, and it
sends no notifications to a phone whose page is closed.

## What you need

- A computer that stays on, Linux or Mac, with [Docker](https://docs.docker.com/get-docker/)
  and Docker Compose.
- A host name or IP address where your Mac can reach that computer on ports **8443** and
  **8444**, and your phone on **8444**.
- For a phone, that address must be HTTPS with a certificate phones already trust.

"Mac" on this page means the computer mesimon runs on. Linux works the same way.

## 1. Make a folder

```sh
mkdir -p mesimon-relay/certs
cd mesimon-relay
```

Save this in it as `docker-compose.yml`:

```yaml
name: mesimon-relay

services:
  relay:
    image: ghcr.io/amitozalvo/mesimon-relay:latest
    depends_on:
      postgres:
        condition: service_healthy
    environment:
      TLS_HOSTNAME: ${RELAY_HOST:?set RELAY_HOST in .env}
      WEB_ORIGIN: https://${RELAY_HOST}:8444
      REGISTRATION: ${REGISTRATION:-open}
      DATABASE_URL: host=/var/run/postgresql user=mesimon dbname=mesimon
    volumes:
      - ./certs:/certs:ro
      - certificate:/var/lib/relay/tls
      - socket:/var/run/postgresql
    ports:
      - "8443:8443"
      - "8444:8444"
    restart: unless-stopped

  # No password: the database has no network, and only the relay shares its socket.
  postgres:
    image: postgres:16-alpine
    network_mode: none
    environment:
      POSTGRES_USER: mesimon
      POSTGRES_DB: mesimon
      POSTGRES_HOST_AUTH_METHOD: trust
    volumes:
      - database:/var/lib/postgresql/data
      - socket:/var/run/postgresql
    healthcheck:
      test: ["CMD", "pg_isready", "-h", "127.0.0.1", "-U", "mesimon"]
      interval: 2s
      retries: 30
    restart: unless-stopped

volumes:
  certificate:
  database:
  socket:
```

Beside it, make a file named `.env` with your relay's address, no `https://` and no port:

```sh
RELAY_HOST=relay.example.com
```

Choose the address you will keep: phones pair with it, and pair again if it changes.

## 2. Add your certificate

Put your trusted certificate for that address in `certs/` as `fullchain.pem`, and its private
key as `privkey.pem`. On Linux, then give the folder to the relay, even if you leave it empty:

```sh
sudo chown -R 10001 certs
```

With `certs/` empty, the relay makes a certificate of its own. Your Mac can use that one, and a
phone cannot. Changing from one to the other later signs your Mac out, so decide now.

## 3. Start it

```sh
docker compose up -d
docker compose logs relay
```

The log has a line like this, with your address and a 64-character pin:

```
relay: self-hosted clients sign in with: relay.example.com:8443 3f9c…
```

The pin is the certificate's fingerprint. With it, your Mac accepts that certificate and no other.

## 4. Connect mesimon

1. Open your board and press `esc`, then choose **Remote Control** and **Set up your phone**.
   **Account & plan** opens. If this Mac is already signed in to another relay, press `a` in
   Remote Control and choose **Sign out of this Mac** first.
2. Type a display name and press `enter`.
3. In **Relay**, press `ctrl-u` to clear the address already there. Then type yours:
   - with your own trusted certificate, the address alone: `relay.example.com:8443`
   - with the certificate the relay made, the address, a space, and the pin from the log
4. Press `enter`. The license key row is gone and **Sign in** takes its place. Press `enter` again.

Leave the pin out with a trusted certificate, because the pin changes at every renewal.

## 5. Pair your phone

1. Choose **Show the QR code** and scan it with your phone's camera.
2. The page opens at `https://relay.example.com:8444` with the code filled in. Press **Connect**.

Your terminal says the phone is ready. The code works once, within ten minutes, and a new one
replaces it when it runs out.

## Close it to newcomers

Until you say otherwise, anyone who can reach port 8443 can sign their own mesimon in to your
relay. They cannot see your boards. Once your computers are signed in, add this to `.env` and
run `docker compose up -d`:

```sh
REGISTRATION=code
```

Everyone signed in stays signed in, and you can still pair phones. To let in one more computer,
make a code and enter it as the license key:

```sh
docker compose exec relay mesimon-relay code mint --database-url-file private/database-url --label laptop --forever
```

## Upgrade

Upgrade the relay when you upgrade mesimon, relay first:

```sh
docker compose pull
docker compose up -d
```

Sign-ins and pairings are kept. After you replace the files in `certs/`, repeat the `chown` from
step 2 on Linux, then run `docker compose restart relay`.

## Back up and restore

```sh
docker compose exec -T postgres pg_dump -U mesimon -Fc mesimon > relay.dump
docker compose cp relay:/var/lib/relay/tls ./certificate-backup
```

Keep both somewhere private, with `docker-compose.yml`, `.env` and `certs/`. The certificate
folder holds a private key.

To restore on a new computer, put those files back in a folder. If the relay made its own
certificate, copy it into `certs/` so the pin stays the same:

```sh
cp certificate-backup/relay-cert.pem certs/fullchain.pem
cp certificate-backup/relay-key.pem certs/privkey.pem
```

On Linux, run the `chown` from step 2 again. Then:

```sh
docker compose up -d --wait postgres
docker compose exec -T postgres pg_restore -U mesimon -d mesimon < relay.dump
docker compose up -d
```

`docker compose down` stops the relay and keeps its data. Adding `-v` deletes the data.

## If something is wrong

| You see | Do this |
|---|---|
| `invalid request` when signing in | Clear **Relay** with `ctrl-u` and enter the address again. |
| `This relay needs a license key.` | The relay is closed to newcomers: make a code, as above. |
| `may not open the certs folder` in the log | On Linux, run the `chown` from step 2. |
| `is missing or may not be read` in the log | Put both files in `certs/`, and on Linux run the `chown` from step 2. |
| The phone warns about the certificate | It is not one the phone trusts, or it is for another address. |

## License

The relay image is free to run for yourself or inside your organization. Its source code is not
public: this repository is mesimon itself, not the relay. The image has its own license and is not
covered by mesimon's Apache-2.0: you may not redistribute it or offer it as a service. The full
terms are in the image:

```sh
docker compose exec relay cat /usr/share/licenses/mesimon-relay/LICENSE.txt
```
