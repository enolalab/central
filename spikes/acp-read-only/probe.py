#!/usr/bin/env python3
"""Minimal ACP v1 probe for the read-only leader spike.

Usage:
  probe.py <cwd> [--mode M] [--config id=value] [--prompt TEXT] [--timeout S] -- <agent argv...>

Without --prompt: initialize + session/new, print agent capabilities, modes and
configOptions. With --prompt: optionally select a mode/config, send one prompt
and log every tool call, permission request and client fs/terminal request.
Permission requests are always answered "cancelled", exactly like Central's
read-only ACP sessions. Client fs/terminal requests are refused.
"""
import argparse
import json
import queue
import subprocess
import sys
import threading
import time

ap = argparse.ArgumentParser()
ap.add_argument("cwd")
ap.add_argument("--mode")
ap.add_argument("--config", action="append", default=[], help="configId=value")
ap.add_argument("--prompt")
ap.add_argument("--timeout", type=float, default=180)
split = sys.argv.index("--")
a = ap.parse_args(sys.argv[1:split])
argv = sys.argv[split + 1:]

p = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                     stderr=subprocess.PIPE, cwd=a.cwd, text=True, bufsize=1)
inbox = queue.Queue()
threading.Thread(target=lambda: [inbox.put(line) for line in p.stdout], daemon=True).start()
err_lines = []
threading.Thread(target=lambda: [err_lines.append(line) for line in p.stderr], daemon=True).start()
next_id = [0]


def send(obj):
    p.stdin.write(json.dumps(obj) + "\n")
    p.stdin.flush()


def log(tag, obj):
    print(f"[{tag}] {json.dumps(obj, ensure_ascii=False)[:1500]}", flush=True)


def handle(msg):
    method = msg.get("method")
    if method == "session/update":
        update = msg["params"]["update"]
        kind = update.get("sessionUpdate")
        if kind in ("tool_call", "tool_call_update"):
            log("TOOL", {k: update.get(k) for k in
                         ("sessionUpdate", "toolCallId", "title", "kind", "status", "rawInput", "locations")})
        elif kind == "agent_message_chunk":
            print(update.get("content", {}).get("text", ""), end="", flush=True)
        elif kind in ("current_mode_update", "config_option_update"):
            log("UPDATE", update)
    elif method == "session/request_permission":
        log("PERMISSION", msg["params"])
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"outcome": {"outcome": "cancelled"}}})
    elif method is not None and "id" in msg:
        log("CLIENT-REQUEST-REFUSED", msg)
        send({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32601, "message": "not supported"}})


def request(method, params, timeout=60):
    next_id[0] += 1
    rid = next_id[0]
    send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
    end = time.time() + timeout
    while time.time() < end:
        try:
            line = inbox.get(timeout=1)
        except queue.Empty:
            if p.poll() is not None:
                break
            continue
        try:
            msg = json.loads(line)
        except ValueError:
            print("[raw]", line.strip()[:300])
            continue
        if msg.get("id") == rid and "method" not in msg:
            return msg
        handle(msg)
    raise SystemExit(f"timeout waiting for {method}; stderr tail: {''.join(err_lines[-10:])}")


init = request("initialize", {"protocolVersion": 1, "clientCapabilities": {
    "fs": {"readTextFile": False, "writeTextFile": False}, "terminal": False}})
log("INIT", init.get("result", init))
new = request("session/new", {"cwd": a.cwd, "mcpServers": []})
result = new.get("result", new)
session = result.get("sessionId")
log("MODES", result.get("modes"))
for option in result.get("configOptions") or []:
    log("CONFIG", option)

if a.mode:
    log("SET_MODE", request("session/set_mode", {"sessionId": session, "modeId": a.mode}))
for item in a.config:
    config_id, value = item.split("=", 1)
    reply = request("session/set_config_option", {"sessionId": session, "configId": config_id, "value": value})
    log("SET_CONFIG", reply.get("error") or "ok")
if a.prompt:
    reply = request("session/prompt", {"sessionId": session,
                                       "prompt": [{"type": "text", "text": a.prompt}]}, timeout=a.timeout)
    print()
    log("PROMPT_DONE", reply.get("result", reply))
p.terminate()
