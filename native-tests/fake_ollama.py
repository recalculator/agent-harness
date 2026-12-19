"""Deterministic misbehaving Ollama stand-in for native failure tests.
Modes (first path segment of the base URL): /cutoff -> streams half a reply then
drops the connection; /garbage -> returns non-JSON; /ok -> a normal tiny reply.
Run: python3 fake_ollama.py <port>"""
import json, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MODELS = {"models": [{"name": "qwen3:8b", "size": 5200000000, "details": {"parameter_size": "8.2B", "family": "qwen3", "quantization_level": "Q4_K_M"}}]}

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def _json(self, obj, code=200):
        b = json.dumps(obj).encode()
        self.send_response(code); self.send_header("Content-Type", "application/json"); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def mode_path(self):
        parts = self.path.strip("/").split("/", 1)
        return parts[0], "/" + (parts[1] if len(parts) > 1 else "")
    def do_GET(self):
        _, p = self.mode_path()
        if p == "/api/tags": return self._json(MODELS)
        if p == "/api/version": return self._json({"version": "fake-fixture"})
        if p == "/api/ps": return self._json({"models": []})
        self._json({"error": "not found"}, 404)
    def do_POST(self):
        mode, p = self.mode_path()
        n = int(self.headers.get("Content-Length", 0)); self.rfile.read(n)
        if p == "/api/show": return self._json({"capabilities": ["completion", "tools"], "model_info": {"qwen3.context_length": 40960}})
        if p != "/api/chat": return self._json({"error": "not found"}, 404)
        self.send_response(200); self.send_header("Content-Type", "application/x-ndjson"); self.send_header("Connection", "close"); self.end_headers()
        if mode == "garbage":
            self.wfile.write(b"<html>502 Bad Gateway</html>\n"); self.wfile.flush(); return
        for word in ["This ", "reply ", "will "]:
            self.wfile.write((json.dumps({"message": {"role": "assistant", "content": word}, "done": False}) + "\n").encode()); self.wfile.flush(); time.sleep(0.3)
        if mode == "cutoff":
            self.close_connection = True; return  # drop before the final "done" record
        self.wfile.write((json.dumps({"message": {"role": "assistant", "content": "finish."}, "done": False}) + "\n" + json.dumps({"done": True, "done_reason": "stop", "eval_count": 4, "eval_duration": 1000000}) + "\n").encode())

ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
