#!/usr/bin/env python3
"""A tiny mock language server speaking LSP over stdio, for editor-lsp tests.

Flags (argv):
  --slow-init      delay the initialize response by 300 ms
  --chunky         write every message in tiny pieces (split-read robustness)
  --ignore-exit    answer `shutdown` but never exit (forces the client to kill)
  --fail-init      answer `initialize` with an error

Behaviour is otherwise keyed on the document URI's basename:
  * didOpen/didChange publish a diagnostic on every line containing "BAD"
    (columns are UTF-16, as the protocol requires) and on "WARN" (warning).
    didClose publishes an empty list.
  * didOpen with a URI containing "crash" kills the server (exit code 3).
  * completion: URI containing "array" -> array form, else CompletionList.
    The item detail echoes the UTF-16 position the client sent.
  * hover: "nohover" -> null, "fail" -> error response, "crash" -> exit 4
    without answering, else markdown that echoes the position received.
  * signatureHelp: canned (emoji in the label, offset + string params).
  * definition: "scalar" -> Location, "link" -> LocationLink[] into
    <root>/target.rs, else Location[] pointing back at the same document.
"""
import json
import os
import sys
import time

ARGS = set(sys.argv[1:])
stdin = sys.stdin.buffer
stdout = sys.stdout.buffer

docs = {}
root_uri = None
initialized = False
shutdown_seen = False


def send(msg):
    ensure_ascii = "--chunky" not in ARGS
    body = json.dumps(msg, ensure_ascii=ensure_ascii).encode("utf-8")
    data = b"Content-Length: %d\r\n\r\n" % len(body) + body
    if "--chunky" in ARGS:
        for i in range(0, len(data), 3):
            stdout.write(data[i : i + 3])
            stdout.flush()
    else:
        stdout.write(data)
        stdout.flush()


def log(text):
    send({"jsonrpc": "2.0", "method": "window/logMessage", "params": {"type": 3, "message": text}})


def read_message():
    length = None
    while True:
        line = stdin.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        name, _, value = line.decode("ascii").partition(":")
        if name.lower() == "content-length":
            length = int(value.strip())
    if length is None:
        return None
    return json.loads(stdin.read(length).decode("utf-8"))


def utf16_len(s):
    return sum(2 if ord(c) > 0xFFFF else 1 for c in s)


def diagnostics_for(text):
    out = []
    for lineno, line in enumerate(text.split("\n")):
        for token, sev in (("BAD", 1), ("WARN", 2)):
            idx = line.find(token)
            if idx >= 0:
                start = utf16_len(line[:idx])
                out.append(
                    {
                        "range": {
                            "start": {"line": lineno, "character": start},
                            "end": {"line": lineno, "character": start + len(token)},
                        },
                        "severity": sev,
                        "code": "E001" if sev == 1 else 42,
                        "source": "mock",
                        "message": "found " + token,
                    }
                )
    return out


def publish(uri, version, text):
    send(
        {
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {"uri": uri, "version": version, "diagnostics": diagnostics_for(text)},
        }
    )


def reply(req, result):
    send({"jsonrpc": "2.0", "id": req["id"], "result": result})


def reply_error(req, code, message):
    send({"jsonrpc": "2.0", "id": req["id"], "error": {"code": code, "message": message}})


def pos_of(req):
    p = req["params"]["position"]
    return p["line"], p["character"]


def handle(req):
    global root_uri, initialized, shutdown_seen
    method = req.get("method")
    params = req.get("params") or {}
    uri = (params.get("textDocument") or {}).get("uri", "")
    name = uri.rsplit("/", 1)[-1]  # behaviour keys on the basename only

    if method == "initialize":
        if "--slow-init" in ARGS:
            time.sleep(0.3)
        if "--fail-init" in ARGS:
            return reply_error(req, -32603, "init refused")
        root_uri = params.get("rootUri")
        reply(
            req,
            {
                "capabilities": {
                    "textDocumentSync": 1,
                    "hoverProvider": True,
                    "definitionProvider": True,
                    "completionProvider": {"triggerCharacters": [".", ":"]},
                    "signatureHelpProvider": {"triggerCharacters": ["(", ","]},
                },
                "serverInfo": {"name": "mock"},
            },
        )
        return
    if method == "initialized":
        initialized = True
        log("mock: initialized")
        send({"jsonrpc": "2.0", "id": "cfg-1", "method": "workspace/configuration",
              "params": {"items": [{"section": "a"}, {"section": "b"}]}})
        send({"jsonrpc": "2.0", "id": "reg-1", "method": "client/registerCapability",
              "params": {"registrations": []}})
        send({"jsonrpc": "2.0", "id": "odd-1", "method": "custom/unknown", "params": {}})
        return
    if method is None and "id" in req:
        # A response to one of our server->client requests.
        if req["id"] == "cfg-1":
            log("mock: config-reply:%d" % len(req.get("result") or []))
        elif req["id"] == "reg-1":
            log("mock: register-reply:%r" % (req.get("result"),))
        elif req["id"] == "odd-1":
            log("mock: odd-reply:%s" % (req.get("error") or {}).get("code"))
        return
    if not initialized and method not in ("exit",):
        log("mock: VIOLATION %s before initialized" % method)

    if method == "textDocument/didOpen":
        td = params["textDocument"]
        docs[td["uri"]] = td["text"]
        if "crash" in td["uri"].rsplit("/", 1)[-1]:
            os._exit(3)
        log("mock: didOpen v%d lang=%s" % (td["version"], td["languageId"]))
        publish(td["uri"], td["version"], td["text"])
    elif method == "textDocument/didChange":
        td = params["textDocument"]
        text = params["contentChanges"][-1]["text"]
        docs[td["uri"]] = text
        publish(td["uri"], td["version"], text)
    elif method == "textDocument/didSave":
        log("mock: didSave %s len=%d" % (uri, len(params.get("text", ""))))
    elif method == "textDocument/didClose":
        docs.pop(uri, None)
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
              "params": {"uri": uri, "diagnostics": []}})
    elif method == "textDocument/completion":
        line, ch = pos_of(req)
        if "array" in name:
            reply(req, [{"label": "only"}])
        else:
            reply(
                req,
                {
                    "isIncomplete": True,
                    "items": [
                        {
                            "label": "println",
                            "kind": 3,
                            "detail": "pos=%d:%d" % (line, ch),
                            "documentation": {"kind": "markdown", "value": "Prints **text**"},
                            "insertText": "println!",
                            "filterText": "print",
                            "sortText": "0001",
                            "textEdit": {
                                "range": {
                                    "start": {"line": line, "character": max(0, ch - 2)},
                                    "end": {"line": line, "character": ch},
                                },
                                "newText": "println",
                            },
                        },
                        {"label": "weird", "kind": 999},
                    ],
                },
            )
    elif method == "textDocument/hover":
        line, ch = pos_of(req)
        if "crash" in name:
            os._exit(4)
        if "fail" in name:
            reply_error(req, -32803, "hover failed")
        elif "nohover" in name:
            reply(req, None)
        else:
            reply(req, {"contents": {"kind": "markdown", "value": "**bold** pos=%d:%d" % (line, ch)}})
    elif method == "textDocument/signatureHelp":
        reply(
            req,
            {
                "signatures": [
                    {
                        "label": "\U0001F600(a: i32, b)",
                        "documentation": {"kind": "plaintext", "value": "sig docs"},
                        "parameters": [{"label": [3, 9]}, {"label": "b"}],
                    }
                ],
                "activeSignature": 0,
                "activeParameter": 1,
            },
        )
    elif method == "textDocument/definition":
        line, ch = pos_of(req)
        rng = {"start": {"line": 0, "character": 5}, "end": {"line": 0, "character": 11}}
        if "scalar" in name:
            reply(req, {"uri": uri, "range": rng})
        elif "link" in name:
            target = root_uri + "/target.rs"
            reply(req, [{"originSelectionRange": rng, "targetUri": target,
                         "targetRange": rng, "targetSelectionRange": rng}])
        else:
            reply(req, [{"uri": uri, "range": rng}, {"uri": uri, "range": rng}])
    elif method == "shutdown":
        shutdown_seen = True
        reply(req, None)
    elif method == "exit":
        if "--ignore-exit" in ARGS:
            while True:
                time.sleep(60)
        sys.exit(0 if shutdown_seen else 1)
    elif "id" in req:
        reply_error(req, -32601, "method not found: %s" % method)


def main():
    sys.stderr.write("mock: starting\n")
    sys.stderr.flush()
    while True:
        msg = read_message()
        if msg is None:
            return
        handle(msg)


if __name__ == "__main__":
    main()
