#!/usr/bin/env python3
"""Authenticated HTTPS gateway for Bedrock's trusted local serial link.

The gateway tokenizes and forwards requests; inference remains in Bedrock.
Task execution is independently authorized and restricted to rootless Podman.
"""
import argparse
import hmac
import http.server
import ipaddress
import json
import os
import re
import selectors
import socket
import ssl
import subprocess
import threading
import time
import uuid

MODEL = "Qwen/Qwen2.5-0.5B-Instruct"
PROMPT = b"bedrock> "
CONTEXT = 64
VOCAB = 151936
MAX_BODY = 8192
MAX_RESPONSE = 65536
TOKEN_PATTERN = re.compile(r"[A-Za-z0-9_-]{32,128}")
IMAGE_PATTERN = re.compile(r"sha256:[0-9a-f]{64}")


class ApiError(Exception):
    def __init__(self, status, message):
        self.status, self.message = status, message


class Guest:
    """One exclusive transport; failures desynchronize it, so fail closed."""
    def __init__(self, link, tokenizer, timeout=120):
        self.link, self.tokenizer, self.timeout = link, tokenizer, timeout
        self.buf = bytearray()
        self.lock = threading.Lock()
        self.healthy = False

    def _read_prompt(self, timeout):
        deadline = time.monotonic() + timeout
        while PROMPT not in self.buf:
            if time.monotonic() >= deadline:
                raise TimeoutError("guest deadline")
            chunk = self.link.read(4096)
            if chunk:
                self.buf.extend(chunk)
            if len(self.buf) > MAX_RESPONSE:
                raise RuntimeError("guest response limit")
        n = self.buf.index(PROMPT) + len(PROMPT)
        data = bytes(self.buf[:n])
        del self.buf[:n]
        return data

    def start(self):
        boot = self._read_prompt(180)
        if b"OK boot-services-exited" not in boot or b"OK llm-ready model=Qwen2.5-0.5B-Instruct" not in boot:
            raise RuntimeError("Bedrock did not boot Qwen; start gateway before target boot")
        self.healthy = True

    def chat(self, prompt, budget):
        if not isinstance(prompt, str) or not prompt.strip() or len(prompt) > 2048:
            raise ApiError(400, "one nonempty user prompt of at most 2048 characters required")
        if any(x in prompt for x in ("<|im_start|>", "<|im_end|>", "<|endoftext|>")):
            raise ApiError(400, "reserved chat delimiter")
        if type(budget) is not int or not 1 <= budget <= CONTEXT:
            raise ApiError(400, "invalid max_tokens")
        chat = "<|im_start|>user\n" + prompt + "<|im_end|>\n<|im_start|>assistant\n"
        ids = self.tokenizer.encode(chat, add_special_tokens=False).ids
        if not ids or len(ids)+budget > CONTEXT or any(not 0 <= i < VOCAB for i in ids):
            raise ApiError(400, "prompt plus max_tokens must fit 64-token context")
        if not self.lock.acquire(blocking=False):
            raise ApiError(429, "model busy")
        try:
            if not self.healthy:
                raise ApiError(503, "guest offline; reboot target and restart gateway")
            try:
                cmd = f"generate {budget} " + " ".join(map(str, ids)) + "\n"
                self.link.write(cmd.encode("ascii"))
                response = self._read_prompt(self.timeout)
                tokens = [int(t) for t in re.findall(rb"OK token=(\d+)\r?\n", response)]
                count = re.findall(rb"OK generation-done count=(\d+)\r?\n", response)
                if b"ERR " in response or len(count) != 1 or int(count[0]) != len(tokens) or len(tokens) > budget or any(t >= VOCAB for t in tokens):
                    raise RuntimeError("invalid guest generation")
                reply = self.tokenizer.decode(tokens, skip_special_tokens=True)
            except Exception:
                self.healthy = False
                raise ApiError(502, "guest generation failed; transport disabled")
            return {
                "id": "chatcmpl-" + uuid.uuid4().hex, "object": "chat.completion",
                "created": int(time.time()), "model": MODEL,
                "choices": [{"index": 0, "message": {"role": "assistant", "content": reply},
                             "finish_reason": "length" if len(tokens) == budget else "stop"}],
                "usage": {"prompt_tokens":len(ids), "completion_tokens":len(tokens),
                          "total_tokens":len(ids)+len(tokens)},
            }
        finally:
            self.lock.release()


class SocketLink:
    def __init__(self, port):
        deadline = time.monotonic()+30
        while True:
            try:
                self.sock = socket.create_connection(("127.0.0.1",port), timeout=1)
                break
            except OSError:
                if time.monotonic() >= deadline:
                    raise
                time.sleep(.2)
        self.sock.settimeout(.25)

    def read(self,n):
        try:
            data = self.sock.recv(n)
            if not data:
                raise EOFError("serial bridge disconnected")
            return data
        except socket.timeout:
            return b""

    def write(self,data):
        self.sock.sendall(data)


class SerialLink:
    def __init__(self, path):
        import serial
        self.port = serial.Serial(path,115200,timeout=.25,write_timeout=2,exclusive=True if os.name=="posix" else None)
        self.port.reset_input_buffer()

    def read(self,n):
        return self.port.read(n)

    def write(self,data):
        if self.port.write(data) != len(data):
            raise IOError("short serial write")
        self.port.flush()


class Sandbox:
    """Explicit opt-in, local immutable image, no host shell or host mounts."""
    def __init__(self, image, timeout=15):
        if os.name != "posix" or os.geteuid() == 0 or not IMAGE_PATTERN.fullmatch(image):
            raise ValueError("sandbox requires non-root Linux and a local sha256 image ID")
        rootless = subprocess.check_output(["podman","info","--format","{{.Host.Security.Rootless}}"], timeout=10).strip()
        if rootless != b"true":
            raise ValueError("rootless Podman required")
        subprocess.run(["podman","image","exists",image],timeout=10,check=True)
        self.image, self.timeout = image, timeout
        # Do not pass gateway bearer keys or arbitrary environment secrets
        # into the container runtime's process environment.
        self.env = {k:os.environ[k] for k in ("PATH","HOME","USER","LOGNAME","XDG_RUNTIME_DIR","LANG","XDG_CONFIG_HOME","XDG_DATA_HOME") if k in os.environ}
        self.lock = threading.Lock()
        self.healthy = True

    def command(self,name,script):
        return ["podman","run","--name",name,"--pull=never","--network=none","--read-only",
                "--read-only-tmpfs=false","--image-volume=ignore","--tmpfs","/tmp:rw,noexec,nosuid,nodev,size=16777216",
                "--cap-drop=all","--security-opt=no-new-privileges","--user=65534:65534",
                "--pids-limit=32","--memory=128m","--memory-swap=128m","--cpus=0.5",
                "--ulimit=nofile=64:64","--ulimit=fsize=1048576:1048576","--log-driver=none",
                "--http-proxy=false","--no-hosts",f"--timeout={self.timeout+1}","--entrypoint=/bin/sh",
                self.image,"-c",script]

    def run(self,script):
        if not isinstance(script,str) or not script.strip() or len(script.encode("utf-8")) > 4096 or "\x00" in script:
            raise ApiError(400,"command must be a nonempty UTF-8 shell string of at most 4096 bytes")
        if not self.lock.acquire(blocking=False):
            raise ApiError(429,"sandbox busy")
        name = "bedrock-"+uuid.uuid4().hex
        process = None
        output = bytearray()
        stopped = None
        code = None
        cleanup = True
        try:
            if not self.healthy:
                raise ApiError(503,"sandbox disabled")
            process = subprocess.Popen(self.command(name,script),stdin=subprocess.DEVNULL,
                                       stdout=subprocess.PIPE,stderr=subprocess.STDOUT,env=self.env)
            deadline = time.monotonic()+self.timeout
            with selectors.DefaultSelector() as selector:
                selector.register(process.stdout,selectors.EVENT_READ)
                while True:
                    remaining = deadline-time.monotonic()
                    if remaining <= 0:
                        stopped = "timeout"
                        break
                    if not selector.select(remaining):
                        continue
                    chunk = os.read(process.stdout.fileno(),4096)
                    if not chunk:
                        try:
                            code = process.wait(timeout=max(.1,remaining))
                        except subprocess.TimeoutExpired:
                            stopped = "timeout"
                        break
                    room = 16384-len(output)
                    output.extend(chunk[:room])
                    if len(chunk) > room:
                        stopped = "output_limit"
                        break
        finally:
            try:
                if process is not None:
                    if process.poll() is None:
                        process.kill()
                        process.wait(timeout=3)
                    process.stdout.close()
                    # Not --rm: cleanup is checked explicitly, including timeout.
                    r = subprocess.run(["podman","rm","--force","--time","0","--ignore",name],
                                       stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,timeout=20,env=self.env)
                    # Podman uses exit code 1 for a missing container. Do not
                    # trust cleanup until the runtime confirms it is absent.
                    exists = subprocess.run(["podman","container","exists",name],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,timeout=5,env=self.env)
                    cleanup = r.returncode == 0 and exists.returncode == 1
            except (OSError,subprocess.SubprocessError):
                cleanup = False
            finally:
                if not cleanup:
                    self.healthy = False
                self.lock.release()
        if not cleanup:
            raise ApiError(503,"sandbox cleanup failed; disabled pending operator review")
        if code in (125,126,127) and stopped is None:
            raise ApiError(502,"sandbox could not run the requested shell")
        return {"exit_code":code,"output":output.decode("utf-8",errors="replace"),
                "stopped":stopped,"execution":"rootless-podman","network":"disabled"}


class RateLimit:
    def __init__(self, count=12, period=60):
        self.count,self.period=count,period
        self.times={}
        self.lock=threading.Lock()

    def take(self,scope):
        now=time.monotonic()
        with self.lock:
            times=[t for t in self.times.get(scope,[]) if now-t < self.period]
            allowed=len(times)<self.count
            if allowed:
                times.append(now)
            self.times[scope]=times
            return allowed


class Server(http.server.ThreadingHTTPServer):
    daemon_threads=True
    request_queue_size=8
    allow_reuse_address=True

    def __init__(self, address, context, guest, sandbox, api_key, task_key, rate=12):
        self.context,self.guest,self.sandbox=context,guest,sandbox
        self.api_key,self.task_key=api_key,task_key
        self.slots=threading.BoundedSemaphore(8)
        self.rate=RateLimit(rate)
        super().__init__(address,Handler)

    def process_request(self,request,address):
        if not self.slots.acquire(blocking=False):
            self.shutdown_request(request)
            return
        try:
            super().process_request(request,address)
        except BaseException:
            self.slots.release()
            raise

    def process_request_thread(self,request,address):
        try:
            request.settimeout(5)
            with self.context.wrap_socket(request,server_side=True) as secure:
                # The server's main accept loop never blocks on a TLS handshake.
                self.finish_request(secure,address)
        except (OSError,ssl.SSLError):
            pass
        finally:
            self.shutdown_request(request)
            self.slots.release()


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version="HTTP/1.0"
    server_version="BedrockGateway/1"
    sys_version=""

    def log_message(self,*args):
        # No tokens, prompts, commands, headers, or response bodies in logs.
        pass

    def result(self,status,payload):
        data=json.dumps(payload,ensure_ascii=True,separators=(",",":")).encode()
        self.send_response(status)
        self.send_header("Content-Type","application/json")
        self.send_header("Content-Length",str(len(data)))
        self.send_header("Cache-Control","no-store")
        self.send_header("X-Content-Type-Options","nosniff")
        self.send_header("Connection","close")
        self.end_headers()
        self.wfile.write(data)
        self.close_connection=True

    def authorized(self,scope):
        expected=self.server.task_key if scope=="task" else self.server.api_key
        values=self.headers.get_all("Authorization",[])
        if len(values)!=1 or not values[0].startswith("Bearer "):
            raise ApiError(401,"bearer token required")
        supplied=values[0][7:]
        if not expected or not TOKEN_PATTERN.fullmatch(supplied) or not hmac.compare_digest(supplied,expected):
            raise ApiError(403,"invalid credentials or scope")
        if not self.server.rate.take(scope):
            raise ApiError(429,"rate limit exceeded")

    def body(self):
        lengths=self.headers.get_all("Content-Length",[])
        if self.headers.get_all("Transfer-Encoding") or len(lengths)!=1 or not re.fullmatch(r"[0-9]{1,8}",lengths[0]):
            raise ApiError(400,"one Content-Length required; chunked bodies unsupported")
        if self.headers.get_content_type()!="application/json":
            raise ApiError(415,"application/json required")
        n=int(lengths[0])
        if not 0<n<=MAX_BODY:
            raise ApiError(413,"body size limit")
        raw=self.rfile.read(n)
        if len(raw)!=n:
            raise ApiError(400,"incomplete body")
        try:
            def unique(pairs):
                result={}
                for k,v in pairs:
                    if k in result: raise ValueError("duplicate JSON key")
                    result[k]=v
                return result
            data=json.loads(raw,object_pairs_hook=unique,parse_constant=lambda _: (_ for _ in ()).throw(ValueError("invalid JSON constant")))
        except (ValueError,UnicodeError,RecursionError):
            raise ApiError(400,"invalid JSON")
        if not isinstance(data,dict):
            raise ApiError(400,"JSON object required")
        return data

    def dispatch(self,method):
        try:
            # Consume one bounded request body before sending a rejection.
            # Closing TLS while a client is still sending body bytes can reset
            # the connection and hide the intended HTTP error response.
            data=self.body() if method=="POST" else None
            if self.path=="/v1/tasks" and method=="POST":
                self.authorized("task")
                if set(data)!={"command"}:
                    raise ApiError(400,"only command is supported")
                if self.server.sandbox is None:
                    raise ApiError(503,"sandbox disabled")
                payload=self.server.sandbox.run(data["command"])
            else:
                self.authorized("model")
                guest=self.server.guest
                if self.path=="/health" and method=="GET":
                    payload={"guest_ready":bool(guest and guest.healthy),
                             "sandbox_ready":bool(self.server.sandbox and self.server.sandbox.healthy)}
                elif self.path=="/v1/models" and method=="GET":
                    payload={"object":"list","data":[{"id":MODEL,"object":"model","owned_by":"bedrock"}] if guest and guest.healthy else []}
                elif self.path=="/v1/chat/completions" and method=="POST":
                    if not guest:
                        raise ApiError(503,"model unavailable")
                    if set(data)-{"model","messages","max_tokens","stream"} or data.get("model")!=MODEL or data.get("stream",False) is not False:
                        raise ApiError(400,"only non-streaming Qwen chat is supported")
                    messages=data.get("messages")
                    if not isinstance(messages,list) or len(messages)!=1 or not isinstance(messages[0],dict) or set(messages[0])!={"role","content"} or messages[0]["role"]!="user":
                        raise ApiError(400,"exactly one user message required")
                    payload=guest.chat(messages[0]["content"],data.get("max_tokens",8))
                else:
                    raise ApiError(404,"unknown endpoint")
            self.result(200,payload)
        except ApiError as exc:
            self.result(exc.status,{"error":{"message":exc.message}})
        except (OSError,ValueError,subprocess.SubprocessError):
            self.result(503,{"error":{"message":"service unavailable"}})

    def do_GET(self): self.dispatch("GET")
    def do_POST(self): self.dispatch("POST")


def tls_context(cert,key,client_ca=None):
    ctx=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version=ssl.TLSVersion.TLSv1_2
    ctx.load_cert_chain(cert,key)
    if client_ca:
        ctx.load_verify_locations(cafile=client_ca)
        ctx.verify_mode=ssl.CERT_REQUIRED
        ctx.verify_flags |= ssl.VERIFY_X509_STRICT
    return ctx


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    link=parser.add_mutually_exclusive_group(required=True)
    link.add_argument("--qemu-port",type=int)
    link.add_argument("--serial")
    link.add_argument("--tasks-only",action="store_true")
    parser.add_argument("--tokenizer",default="target/qwen/tokenizer.json")
    parser.add_argument("--cert",required=True)
    parser.add_argument("--key",required=True)
    parser.add_argument("--client-ca",help="require a certificate signed by this client CA")
    parser.add_argument("--bind",default="127.0.0.1")
    parser.add_argument("--port",type=int,default=8443)
    parser.add_argument("--allow-remote",action="store_true",help="explicitly permit private network access; requires --client-ca")
    parser.add_argument("--sandbox-image",help="local immutable rootless Podman image ID (sha256:...)")
    args=parser.parse_args()
    addr=ipaddress.ip_address(args.bind)
    if addr.version!=4:
        parser.error("IPv4 bind addresses only")
    if not addr.is_loopback and (not args.allow_remote or not args.client_ca):
        parser.error("non-loopback binding requires --allow-remote and client mTLS CA")
    api_key=os.environ.get("BEDROCK_API_KEY","")
    task_key=os.environ.get("BEDROCK_TASK_KEY","") if args.sandbox_image else None
    if not TOKEN_PATTERN.fullmatch(api_key) or (args.sandbox_image and (not TOKEN_PATTERN.fullmatch(task_key) or task_key==api_key)):
        parser.error("use a random 32-128 character BEDROCK_API_KEY and distinct BEDROCK_TASK_KEY for sandbox")
    if args.tasks_only and not args.sandbox_image:
        parser.error("--tasks-only requires --sandbox-image")
    ctx=tls_context(args.cert,args.key,args.client_ca)
    sandbox=Sandbox(args.sandbox_image) if args.sandbox_image else None
    guest=None
    if not args.tasks_only:
        from tokenizers import Tokenizer
        transport=SerialLink(args.serial) if args.serial else SocketLink(args.qemu_port)
        guest=Guest(transport,Tokenizer.from_file(args.tokenizer))
        print("Waiting for Bedrock boot...",flush=True)
        guest.start()
    with Server((args.bind,args.port),ctx,guest,sandbox,api_key,task_key) as server:
        print(f"Bedrock HTTPS gateway on {args.bind}:{args.port}",flush=True)
        server.serve_forever()


if __name__=="__main__":
    main()
