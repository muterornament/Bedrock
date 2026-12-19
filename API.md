# Bedrock HTTPS API and isolated task workers

## Architecture and trust boundaries

Client -> TLS (HTTPS, optional mandatory mutual TLS) -> companion gateway
-> exclusive trusted serial connection -> bare-metal Bedrock kernel.

The gateway requires Python on a **separate companion system**, not inside
Bedrock. It uses the official Qwen tokenizer and translates user text to
BRP1 token IDs. Actual transformer generation is in Bedrock after UEFI
ExitBootServices. There is currently no native guest IP stack, TCP,
Ethernet driver, TLS implementation, DNS, firewall or Wi-Fi. Do not
expose the unauthenticated BRP1 serial/socket transport to any network.

Gateway controls: TLS 1.2+, TLS certificate trust validation by clients,
mutual TLS required for any non-loopback bind, independently scoped random
bearer tokens, constant-time token comparison, bounded concurrency and
per-scope request rate; JSON/body/context size limits, rejected chat-template
delimiters, one in-flight inference, and fail-closed transport errors.
No CORS or prompt/command logging. It is a development server, not an audited
public-internet ingress; deploy on a private LAN/VPN with OS firewall limits
and a hardened reverse proxy if needed. Use proper CA-signed certificates
with SANs, protect key files, do not disable client certificate verification,
and rotate keys. Rate limiting is global per scope, not per user. No token
storage, user accounts, multi-tenant isolation, or automatic key rotation.

## Run locally with QEMU

Prepare the model using QWEN.md, then:

```bash
BEDROCK_QWEN=target/qwen.brq bash scripts/run.sh --socket
```

In another terminal (example local self-signed certificate):

```bash
.venv/bin/pip install tokenizers pyserial
umask 077
mkdir -p target/tls
openssl req -x509 -newkey rsa:2048 -nodes -days 7 \
  -subj /CN=localhost -addext 'subjectAltName=DNS:localhost,IP:127.0.0.1' \
  -addext 'basicConstraints=critical,CA:FALSE' \
  -addext 'keyUsage=critical,digitalSignature,keyEncipherment' \
  -addext 'extendedKeyUsage=serverAuth' \
  -keyout target/tls/server.key -out target/tls/server.crt
export BEDROCK_API_KEY="$(python3 -c 'import secrets;print(secrets.token_urlsafe(32))')"
.venv/bin/python scripts/gateway.py --qemu-port 4444 \
  --cert target/tls/server.crt --key target/tls/server.key
```

A physical target uses `--serial /dev/ttyUSB0` (or COM port on Windows)
instead of `--qemu-port 4444`. Start the gateway before powering on the
target so the initial boot-service/model markers are captured.
Only one client may own the serial connection.

From another shell with the same API key:

```bash
curl --cacert target/tls/server.crt \
  -H "Authorization: Bearer $BEDROCK_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model":"Qwen/Qwen2.5-0.5B-Instruct","messages":[{"role":"user","content":"What is 2 + 2? Answer with a number."}],"max_tokens":8}' \
  https://127.0.0.1:8443/v1/chat/completions
```

Endpoints: authenticated GET /health, GET /v1/models,
POST /v1/chat/completions (OpenAI-style shape, one user message, no streaming
or tools, 64-token context), POST /v1/tasks (separate task key, opt-in).
The API does not run model output as code. Unsupported request fields fail.

## Sandbox shell and other machines (explicit user commands only)

Run the gateway on a non-root Linux worker with rootless Podman, cgroups v2
resource controls and a trusted local image. Review/pin the image digest before
pulling it; for this example the image tag is resolved to the immutable local
image ID after retrieval:

```bash
podman pull docker.io/library/alpine:3.22
image=$(podman image inspect --format '{{.Id}}' docker.io/library/alpine:3.22)
case "$image" in sha256:*) ;; *) image="sha256:$image";; esac
export BEDROCK_TASK_KEY="$(python3 -c 'import secrets;print(secrets.token_urlsafe(32))')"
python3 scripts/gateway.py --tasks-only --sandbox-image "$image" \
  --cert target/tls/server.crt --key target/tls/server.key
```

The model key is still required for health/model endpoints, and task key must
differ. Include --sandbox-image in the inference gateway instead if running
tasks on the same companion. Send explicit work:

```bash
curl --cacert target/tls/server.crt \
  -H "Authorization: Bearer $BEDROCK_TASK_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"command":"echo $((2+2)); uname -m"}' \
  https://127.0.0.1:8443/v1/tasks
```

Each command runs as a non-root container user with no network, no host mounts,
a read-only root, bounded /tmp, no Linux capabilities, no new privileges,
PID/memory/CPU/file-size limits, 15-second wall-time limit, 16 KiB output
limit and forced container cleanup. No host shell, SSH, credentials, privileged
container, or autonomous model actions. Cleanup failure disables subsequent
tasks. Rootless containers reduce risk but are not a hardened VM boundary;
use a dedicated isolated worker for untrusted code rather than a system
containing sensitive data.

To run tasks on another authorized machine, install a task-only gateway there.
Use a private network/VPN; set --bind to its private address, --allow-remote
and --client-ca to the client certificate CA. Use separate keys/certificates
per worker. Clients need trusted server CA and their own client cert/key
(curl --cacert --cert --key). No automatic discovery or arbitrary remote host
control. Native network drivers and an in-kernel API are future work.
