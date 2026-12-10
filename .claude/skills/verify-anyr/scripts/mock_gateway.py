#!/usr/bin/env python3
"""Fake AnyRouter gateway for verify-anyr. Loopback only, stdlib only.
usage: mock_gateway.py <port-file>   (binds a random port, writes it to the file)
Serves /v1/* and /api/v1/* alike (the launcher reads both). Every request path is
logged to stderr so a run can prove which routes anyr hit. /v1/status/<n> answers <n>.
"""
import json, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROUTES = {
    "/v1/me": {"id": "user_1", "email": "verify@example.com", "username": "verify", "balance": 133.83},
    "/v1/key": {"data": {"name": "verify", "label": "verify", "limit": None, "usage": 0}},
    "/v1/credits": {"data": {"balance": 133.83, "total_credits": 150, "total_usage": 16.17}},
    "/v1/models": {"data": [{"id": "smoke/model", "name": "Smoke", "context_length": 8192}]},
}

class H(BaseHTTPRequestHandler):
    def log_message(self, fmt, *a):
        sys.stderr.write(f"mock: {self.command} {self.path}\n"); sys.stderr.flush()
    def any(self):
        n = int(self.headers.get("Content-Length") or 0)
        if n: self.rfile.read(n)
        p = self.path.split("?", 1)[0].rstrip("/")
        p = p[4:] if p.startswith("/api/") else p
        code, body = 200, ROUTES.get(p)
        if p.startswith("/v1/status/"):
            code = int(p.rsplit("/", 1)[1]); body = {"error": {"message": f"status {code}"}}
        elif body is None:
            code, body = 404, {"error": {"message": f"no fixture for {p}"}}
        data = json.dumps(body).encode()
        self.send_response(code); self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
    do_GET = do_POST = do_PATCH = do_DELETE = do_PUT = any

srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
open(sys.argv[1], "w").write(str(srv.server_address[1]))
srv.serve_forever()
