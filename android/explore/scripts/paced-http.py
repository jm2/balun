#!/usr/bin/env python3
"""Serve MPEG-TS files over HTTP at their real-time bitrate, looping, the way
a network tuner streams live TV (no initial burst, no Content-Length).

    scripts/paced-http.py <media-dir> [--bind 127.0.0.1] [--port 8765]
"""
import argparse
import http.server
import json
import os
import subprocess
import time

CHUNK = 188 * 7 * 8  # whole TS packets


def duration(path):
    out = subprocess.run(
        ["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "json", path],
        check=True, capture_output=True, text=True).stdout
    return float(json.loads(out)["format"]["duration"])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("media")
    parser.add_argument("--bind", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8765)
    args = parser.parse_args()
    rates = {}
    for name in sorted(os.listdir(args.media)):
        if name.endswith(".ts"):
            path = os.path.join(args.media, name)
            rates[name] = os.path.getsize(path) / duration(path)
            print(f"{name}: {rates[name] * 8 / 1e6:.1f} Mbit/s", flush=True)

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.0"

        def do_GET(self):
            name = self.path.lstrip("/")
            if name not in rates:
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Type", "video/mp2t")
            self.end_headers()
            rate = rates[name]
            start, sent = time.monotonic(), 0
            try:
                with open(os.path.join(args.media, name), "rb") as f:
                    while True:
                        chunk = f.read(CHUNK)
                        if not chunk:
                            f.seek(0)
                            continue
                        self.wfile.write(chunk)
                        sent += len(chunk)
                        ahead = sent / rate - (time.monotonic() - start)
                        if ahead > 0:
                            time.sleep(ahead)
            except (BrokenPipeError, ConnectionResetError):
                pass
            print(f"{name}: client left after {time.monotonic() - start:.1f}s", flush=True)

        def log_message(self, fmt, *a):
            print(f"{self.address_string()} {fmt % a}", flush=True)

    http.server.ThreadingHTTPServer((args.bind, args.port), Handler).serve_forever()


if __name__ == "__main__":
    main()
