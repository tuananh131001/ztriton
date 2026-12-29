#!/usr/bin/env python3
"""Minimal Jellyfin API + range-capable media server for VM benchmarks."""
import argparse
import math
import os
import re
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from socketserver import TCPServer
from urllib.parse import urlparse


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=18096)
    parser.add_argument("--media", required=True)
    parser.add_argument("--duration", type=float, default=60.0)
    args = parser.parse_args()

    media_path = args.media
    media_size = os.path.getsize(args.media)
    duration_ticks = int(args.duration * 10_000_000)

    item = {
        "Id": "bench",
        "Name": "Bench 1080p",
        "Type": "Movie",
        "Overview": "Local benchmark video",
        "ProductionYear": 2026,
        "RunTimeTicks": duration_ticks,
        "UserData": {"PlaybackPositionTicks": 0, "Played": False},
    }
    items = {"Items": [item], "TotalRecordCount": 1}
    playback_info = {
        "MediaSources": [
            {
                "Id": "bench-source",
                "SupportsDirectPlay": True,
                "SupportsDirectStream": True,
                "MediaStreams": [],
            }
        ],
        "PlaySessionId": "bench-session",
    }

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *values):
            pass

        def send_json(self, payload, status=200):
            import json

            body = json.dumps(payload).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def send_empty(self, status=204):
            self.send_response(status)
            self.send_header("Content-Length", "0")
            self.end_headers()

        def do_POST(self):
            length = int(self.headers.get("Content-Length", "0"))
            if length:
                self.rfile.read(length)
            path = urlparse(self.path).path
            if path.startswith("/Items/") and path.endswith("/PlaybackInfo"):
                return self.send_json(playback_info)
            self.send_json({})

        def do_DELETE(self):
            self.send_empty()

        def do_GET(self):
            parsed = urlparse(self.path)
            path = parsed.path
            if path == "/Users/Me":
                return self.send_json({"Id": "u1", "Name": "bench"})
            if path in ("/UserViews", "/UserItems/Resume", "/Shows/anything/Episodes"):
                return self.send_json({"Items": [], "TotalRecordCount": 0})
            if path == "/Items/Latest":
                return self.send_json([])
            if path == "/Items/bench":
                return self.send_json(item)
            if path == "/Items":
                return self.send_json(items)
            if path.startswith("/Items/") and path.endswith("/PlaybackInfo"):
                return self.send_json(playback_info)
            if path == "/Playback/BitrateTest":
                query = parsed.query
                match = re.search(r"size=(\d+)", query)
                size = int(match.group(1)) if match else 1_000_000
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("Content-Length", str(size))
                self.end_headers()
                chunk = b"\0" * 65536
                remaining = size
                while remaining > 0:
                    piece = chunk[: min(remaining, len(chunk))]
                    self.wfile.write(piece)
                    remaining -= len(piece)
                return
            if path == "/Videos/bench/stream":
                return self.serve_media()
            return self.send_json({"Items": [], "TotalRecordCount": 0})

        def serve_media(self):
            media = open(media_path, "rb")
            range_header = self.headers.get("Range")
            start = 0
            end = media_size - 1
            status = 200
            if range_header:
                match = re.match(r"bytes=(\d*)-(\d*)", range_header)
                if match:
                    if match.group(1):
                        start = int(match.group(1))
                        if match.group(2):
                            end = min(int(match.group(2)), media_size - 1)
                    elif match.group(2):
                        suffix = int(match.group(2))
                        start = max(media_size - suffix, 0)
                    status = 206
            length = max(end - start + 1, 0)
            self.send_response(status)
            self.send_header("Content-Type", "video/mp4")
            self.send_header("Accept-Ranges", "bytes")
            if status == 206:
                self.send_header("Content-Range", f"bytes {start}-{end}/{media_size}")
            self.send_header("Content-Length", str(length))
            self.end_headers()
            media.seek(start)
            remaining = length
            while remaining > 0:
                data = media.read(min(remaining, 1024 * 256))
                if not data:
                    break
                try:
                    self.wfile.write(data)
                except BrokenPipeError:
                    break
                remaining -= len(data)
            media.close()

    class LocalHTTPServer(ThreadingHTTPServer):
        def server_bind(self):
            TCPServer.server_bind(self)
            host, port = self.server_address[:2]
            self.server_name = host
            self.server_port = port

    server = LocalHTTPServer(("127.0.0.1", args.port), Handler)
    server.daemon_threads = True
    print(f"mock jellyfin on 127.0.0.1:{args.port} media={args.media}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
