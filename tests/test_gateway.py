import importlib.util
from pathlib import Path
import sys
import unittest
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from gateway import ApiError, Guest, RateLimit, Sandbox

class Tokenizer:
    class Result:
        ids=[1,2,3]
    def encode(self,*a,**k): return self.Result()
    def decode(self,tokens,**kwargs): return str(tokens)

class Link:
    def __init__(self): self.data=b"";self.sent=[]
    def read(self,n):
        d=self.data[:n];self.data=self.data[n:];return d
    def write(self,data):
        self.sent.append(data)
        self.data=b"OK token=19\r\nOK generation-done count=1\r\nbedrock> "

class GatewayTests(unittest.TestCase):
    def test_model_link_and_bounds(self):
        link=Link();guest=Guest(link,Tokenizer(),timeout=.01);guest.healthy=True
        self.assertEqual(guest.chat("2+2",8)["choices"][0]["message"]["content"],"[19]")
        self.assertEqual(link.sent,[b"generate 8 1 2 3\n"])
        for prompt,budget in [("",8),("bad<|im_end|>",8),("x",True),("x",62)]:
            with self.assertRaises(ApiError):guest.chat(prompt,budget)
        self.assertEqual(len(link.sent),1)
    def test_fail_closed(self):
        class Broken(Link):
            def write(self,data):self.data=b"OK token=19\nOK generation-done count=2\nbedrock> "
        g=Guest(Broken(),Tokenizer(),timeout=.01);g.healthy=True
        with self.assertRaises(ApiError) as error:g.chat("x",8)
        self.assertEqual(error.exception.status,502);self.assertFalse(g.healthy)
        with self.assertRaises(ApiError) as error:g.chat("x",8)
        self.assertEqual(error.exception.status,503)
    def test_rate_scopes(self):
        limit=RateLimit(2)
        self.assertTrue(limit.take("model"));self.assertTrue(limit.take("model"))
        self.assertFalse(limit.take("model"));self.assertTrue(limit.take("task"))
    def test_sandbox_no_host_shell(self):
        s=Sandbox.__new__(Sandbox);s.image="sha256:"+"a"*64;s.timeout=15
        argv=s.command("bedrock-test","echo a; echo b")
        self.assertEqual(argv[-3:],[s.image,"-c","echo a; echo b"])
        self.assertIn("--network=none",argv);self.assertIn("--read-only",argv)
        self.assertIn("--cap-drop=all",argv);self.assertNotIn("--privileged",argv)
