"""Choose a shared local Codex thread and resume it with the invoking profile."""

import json
import os
import subprocess
import sys
import uuid
from datetime import datetime


def request(server, number, method, params):
    message = {"id": number, "method": method, "params": params}
    server.stdin.write(json.dumps(message) + "\n")
    server.stdin.flush()
    for line in server.stdout:
        reply = json.loads(line)
        if reply.get("id") == number:
            if "error" in reply:
                raise RuntimeError(reply["error"]["message"])
            return reply["result"]
    raise RuntimeError("Codex closed the session list")


def display(value):
    return " ".join("".join(c if c.isprintable() else " " for c in value).split())


def choose(server, flags):
    request(server, 1, "initialize", {
        "clientInfo": {"name": "marspot-resume", "version": "1"}
    })
    params = {"currentAccountOnly": False, "archived": False,
              "limit": 20, "sortKey": "updated_at"}
    if "--all" not in flags:
        params["cwd"] = os.getcwd()
    if "--include-non-interactive" in flags:
        params["sourceKinds"] = ["cli", "vscode", "exec", "appServer"]
    while True:
        page = request(server, 2, "thread/list", params)
        rows = page["data"]
        if not rows:
            print("No saved sessions found.", file=sys.stderr)
            return
        if "--last" in flags:
            return rows[0]["id"]
        for index, row in enumerate(rows, 1):
            title = display(row.get("name") or row.get("preview") or "")[:96]
            updated = datetime.fromtimestamp(row["updatedAt"]).strftime("%Y-%m-%d %H:%M")
            directory = "  " + display(row["cwd"]) if "--all" in flags else ""
            print(f"{index:2}  {updated}  {title}  [{row['id']}]{directory}")
        cursor = page.get("nextCursor")
        while True:
            more = ", n for more" if cursor else ""
            answer = input(f"Session (1-{len(rows)}{more}, Enter to cancel): ").strip()
            if not answer or answer == "q":
                return
            if cursor and answer == "n":
                params["cursor"] = cursor
                break
            if answer.isascii() and answer.isdecimal() and len(answer) <= 2:
                index = int(answer)
                if 1 <= index <= len(rows):
                    return rows[index - 1]["id"]


def main():
    with subprocess.Popen(["codex", "app-server", "--listen", "stdio://"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as server:
        try:
            thread = choose(server, sys.argv[1:])
        finally:
            server.terminate()
    if thread:
        os.execlp("codex", "codex", "resume", str(uuid.UUID(thread)))


if __name__ == "__main__":
    try:
        main()
    except (EOFError, KeyboardInterrupt):
        sys.exit(130)
    except (OSError, ValueError, RuntimeError) as error:
        sys.exit(f"marspot resume: {error}")
