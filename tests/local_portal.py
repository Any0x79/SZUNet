"""Opt-in local integration test: python tests/local_portal.py EXE LOCAL_IPV4 GATEWAY."""
import http.server
import ipaddress
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import urllib.parse

exe, ip, gateway = sys.argv[1:]
assert ipaddress.IPv4Address(ip).is_private
events = []
ua = "SZU-Test/2.0"
password = 'test+&=测试'
scenario = "ok"


class Portal(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.client_address[0] != ip:
            self.send_error(403)
            return
        assert self.headers.get("User-Agent") == ua
        req = urllib.parse.urlsplit(self.path)
        events.append(req.path)
        if req.path == "/check" and "/login" not in events:
            self.send_response(302)
            self.send_header("Location", base + "/login")
            self.end_headers()
            return
        if req.path == "/login":
            query = urllib.parse.parse_qs(req.query)
            assert query == {"user_account": ["test"], "user_password": [password]}
            body = (b'portal({"result":1});' if scenario == "ok"
                    else b'{"error":"password_error","result":1}')
        else:
            body = b"Microsoft Connect Test"
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


with tempfile.TemporaryDirectory() as folder, http.server.HTTPServer((ip, 0), Portal) as server:
    base = f"http://{ip}:{server.server_port}"
    threading.Thread(target=server.serve_forever, daemon=True).start()
    ini = Path(folder) / "config.ini"
    ini.write_text(f"""[general]
profile=dorm
user_agent={ua}
[dorm]
username=test
password={password}
gateway_ipv4={gateway}
portal_url={base}/login
allow_insecure_http=true
[probe]
url={base}/check
""", encoding="utf-8")
    for scenario, mode, code, expected in [
        ("check", "--check", 1, ["/check"]),
        ("ok", "--once", 0, ["/check", "/login", "/check"]),
        ("reject", "--once", 1, ["/check", "/login"]),
    ]:
        events.clear()
        result = subprocess.run([exe, "--config", str(ini), mode], timeout=20, capture_output=True)
        print(scenario, result.returncode, result.stdout, result.stderr, events)
        assert result.returncode == code and events == expected
        assert password.encode() not in result.stdout + result.stderr
        if scenario == "reject":
            assert b"paused" in result.stdout
    server.shutdown()
