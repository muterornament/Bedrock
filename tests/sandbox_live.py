#!/usr/bin/env python3
"""Real rootless Podman sandbox + HTTPS task scope integration test."""
import json
from pathlib import Path
import os
import secrets
import ssl
import subprocess
import sys
import tempfile
import threading
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from gateway import Sandbox, Server, tls_context
# cert/request helpers don't require Qwen or tokenizer.
from gateway_boot import certs, request

def main():
    image=os.environ["BEDROCK_SANDBOX_TEST_IMAGE"]
    sandbox=Sandbox(image,timeout=5)
    api_key=secrets.token_urlsafe(32);task_key=secrets.token_urlsafe(32)
    with tempfile.TemporaryDirectory() as tmp:
        d=Path(tmp);certs(d)
        ctx=ssl.create_default_context(cafile=d/"ca.crt")
        ctx.load_cert_chain(d/"client.crt",d/"client.key")
        with Server(("127.0.0.1",0),tls_context(d/"server.crt",d/"server.key",d/"ca.crt"),None,sandbox,api_key,task_key) as server:
            threading.Thread(target=server.serve_forever,daemon=True).start()
            base=f"https://127.0.0.1:{server.server_port}"
            try:
                assert request(base,ctx,"/v1/tasks",api_key,{"command":"echo blocked"})[0]==403
                status,result=request(base,ctx,"/v1/tasks",task_key,{"command":"printf 'sandbox-ok '; echo $((2+2)); id -u; test ! -w /etc && echo readonly; ls /sys/class/net"})
                print("SANDBOX_RESULT_JSON:",json.dumps(result),flush=True)
                assert status==200 and result["exit_code"]==0,result
                assert "sandbox-ok 4" in result["output"] and "65534" in result["output"] and "readonly" in result["output"],result
                assert "eth0" not in result["output"] and "lo" in result["output"],result
                status,timeout=request(base,ctx,"/v1/tasks",task_key,{"command":"sleep 30"})
                assert status==200 and timeout["stopped"]=="timeout",timeout
                status,large=request(base,ctx,"/v1/tasks",task_key,{"command":"yes x"})
                assert status==200 and large["stopped"]=="output_limit" and len(large["output"])<=16384
                leftovers=subprocess.check_output(["podman","ps","-a","--filter","name=bedrock-","--format","{{.Names}}"],text=True).strip()
                assert not leftovers,leftovers
                out=Path("target/sandbox-results.json");out.parent.mkdir(exist_ok=True)
                out.write_text(json.dumps({"execution":result,"timeout":timeout,"bounded_output":True,"containers_cleaned":True},indent=2))
                print("PASS scope isolation, nonroot/read-only/network-none, timeout, output cap and cleanup",flush=True)
            finally:
                server.shutdown()
if __name__=="__main__":main()
