#!/usr/bin/env python3
"""Boot actual Qwen and verify mTLS, authentication and HTTPS completion."""
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from gateway import MODEL, Guest, Server, SocketLink, tls_context

ROOT=Path(__file__).resolve().parents[1]

def certs(directory):
    def cmd(*args):
        subprocess.run(["openssl",*args],cwd=directory,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,check=True)
    cmd("req","-x509","-newkey","rsa:2048","-nodes","-keyout","ca.key","-out","ca.crt","-days","1","-subj","/CN=Bedrock Test CA","-addext","basicConstraints=critical,CA:TRUE,pathlen:0","-addext","keyUsage=critical,keyCertSign,cRLSign","-addext","subjectKeyIdentifier=hash")
    for name in ("server","client"):
        cmd("req","-newkey","rsa:2048","-nodes","-keyout",name+".key","-out",name+".csr","-subj","/CN="+("localhost" if name=="server" else "test-client"))
        common="basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature,keyEncipherment\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n"
        (directory/(name+".ext")).write_text(common+("subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n" if name=="server" else "extendedKeyUsage=clientAuth\n"))
        cmd("x509","-req","-in",name+".csr","-CA","ca.crt","-CAkey","ca.key","-CAcreateserial","-out",name+".crt","-days","1","-extfile",name+".ext")

def request(base,context,path,key=None,data=None):
    headers={}
    if key: headers["Authorization"]="Bearer "+key
    if data is not None:
        headers["Content-Type"]="application/json"
        data=json.dumps(data).encode()
    req=urllib.request.Request(base+path,data=data,headers=headers)
    try:
        with urllib.request.urlopen(req,context=context,timeout=90) as response:
            return response.status,json.load(response)
    except urllib.error.HTTPError as exc:
        return exc.code,json.load(exc)

def main():
    from tokenizers import Tokenizer
    model=ROOT/"target/qwen.brq"
    with socket.socket() as sock:
        sock.bind(("127.0.0.1",0))
        port=sock.getsockname()[1]
    env={**os.environ,"SERIAL_PORT":str(port),"BEDROCK_QWEN":str(model),"BEDROCK_MODEL_TRANSPORT":"fwcfg"}
    with tempfile.TemporaryDirectory() as directory, open(ROOT/"target/gateway-qemu.log","wb") as log:
        directory=Path(directory)
        certs(directory)
        proc=subprocess.Popen(["bash",str(ROOT/"scripts/run.sh"),"--socket"],cwd=ROOT,env=env,stdout=log,stderr=subprocess.STDOUT)
        server=None
        try:
            guest=Guest(SocketLink(port),Tokenizer.from_file(str(ROOT/"target/qwen/tokenizer.json")))
            guest.start()
            key=secrets.token_urlsafe(32)
            task=secrets.token_urlsafe(32)
            server=Server(("127.0.0.1",0),tls_context(directory/"server.crt",directory/"server.key",directory/"ca.crt"),guest,None,key,task,rate=8)
            threading.Thread(target=server.serve_forever,daemon=True).start()
            base=f"https://127.0.0.1:{server.server_port}"
            no_client=ssl.create_default_context(cafile=directory/"ca.crt")
            try:
                request(base,no_client,"/health",key)
                raise AssertionError("mTLS accepted connection without client cert")
            except (urllib.error.URLError,ssl.SSLError,ConnectionError,http.client.RemoteDisconnected):
                print("PASS mTLS rejects missing client certificate",flush=True)
            ctx=ssl.create_default_context(cafile=directory/"ca.crt")
            ctx.load_cert_chain(directory/"client.crt",directory/"client.key")
            assert request(base,ctx,"/health")[0]==401
            assert request(base,ctx,"/health",secrets.token_urlsafe(32))[0]==403
            assert request(base,ctx,"/health",task)[0]==403
            status,health=request(base,ctx,"/health",key)
            assert status==200 and health["guest_ready"]
            assert request(base,ctx,"/v1/tasks",key,{"command":"echo forbidden"})[0]==403
            assert request(base,ctx,"/v1/tasks",task,{"command":"echo disabled"})[0]==503
            body={"model":MODEL,"messages":[{"role":"user","content":"What is 2 + 2? Answer with a number."}],"max_tokens":8}
            assert request(base,ctx,"/v1/chat/completions",key,{**body,"stream":True})[0]==400
            assert request(base,ctx,"/v1/chat/completions",key,{**body,"max_tokens":64})[0]==400
            status,reply=request(base,ctx,"/v1/chat/completions",key,body)
            assert status==200 and reply["choices"][0]["message"]["content"].strip()=="4",reply
            for _ in range(4):
                request(base,ctx,"/health",key)
            assert request(base,ctx,"/health",key)[0]==429
            result={"request":body,"response":reply,"transport":"HTTPS with mTLS to gateway; serial to booted Bedrock",
                    "checks":["missing client certificate rejected","missing and wrong API keys rejected","task/model scopes isolated","sandbox disabled by default","stream/context bounds enforced","rate limiter enforced"]}
            (ROOT/"target/gateway-results.json").write_text(json.dumps(result,indent=2)+"\n")
            print("GATEWAY_RESULT_JSON:",json.dumps(result),flush=True)
        finally:
            if server:
                server.shutdown()
                server.server_close()
            proc.terminate()
            try: proc.wait(timeout=10)
            except subprocess.TimeoutExpired: proc.kill();proc.wait()

if __name__=="__main__":
    main()
