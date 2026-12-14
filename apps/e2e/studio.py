#!/usr/bin/env python3
"""The Mac's side of a phone test: a relay, marspot-remote, and a way to
reach both from the test on the simulator or emulator.

  studio.py --dir <scratch> --host <name or IP the phone dials>
            --bin <target/release> --control <tcp port> --relay <port>
            (--ios <udid> | --android <serial> --adb <adb>)

It makes a throwaway root certificate, `<dir>/root.pem`, and a relay
certificate for --host issued by it; the caller makes the phone trust the
root. Everything listens on loopback only: a simulator shares it, and an
emulator reaches it as 10.0.2.2. It ends on SIGTERM or when its standard
input closes, and takes every process it started with it.

Phones send one HTTP request per command to the control port:
  /pair                a new pairing code
  /log                 how each device got in, one word a line:
                       pair (a pairing), full (a device key), resume (a ticket)
  /down, /up           stop the relay; start it again on the same port
  /mute, /unmute       lose every packet between the phone and the relay
  /finger/<what>       the simulated sensor: match or fail
"""
import argparse
import http.server
import pathlib
import re
import selectors
import signal
import socket
import subprocess
import sys
import threading
import time

ROOT_CNF = """[req]
distinguished_name = dn
x509_extensions = ca
prompt = no
[dn]
CN = Marspot E2E throwaway root
[ca]
basicConstraints = critical,CA:TRUE
keyUsage = critical,keyCertSign
subjectKeyIdentifier = hash
[leaf]
subjectAltName = {san}
extendedKeyUsage = serverAuth
keyUsage = critical,digitalSignature
basicConstraints = critical,CA:FALSE
"""


def new_key(path):
    """A P-256 key in PKCS#8, written with a full-length scalar: LibreSSL
    now and then writes one a byte short, which the relay's TLS refuses."""
    while True:
        run("openssl", "genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:prime256v1",
            "-pkeyopt", "ec_param_enc:named_curve", "-out", path)
        der = subprocess.run(["openssl", "pkey", "-in", path, "-outform", "DER"], check=True, capture_output=True).stdout
        at = der.find(bytes([2, 1, 1, 4]))
        if at >= 0 and der[at + 4] == 32:
            return


def run(*command):
    subprocess.run([str(c) for c in command], check=True, capture_output=True)


def certificates(d, host):
    san = ("IP:" if re.fullmatch(r"[0-9.]+", host) else "DNS:") + host
    (d / "root.cnf").write_text(ROOT_CNF.format(san=san))
    new_key(d / "root.key")
    run("openssl", "req", "-config", d / "root.cnf", "-x509", "-new", "-key", d / "root.key", "-sha256", "-days", "7", "-out", d / "root.pem")
    new_key(d / "relay.key")
    run("openssl", "req", "-config", d / "root.cnf", "-new", "-key", d / "relay.key", "-subj", f"/CN={host}", "-out", d / "relay.csr")
    run("openssl", "x509", "-req", "-in", d / "relay.csr", "-CA", d / "root.pem", "-CAkey", d / "root.key", "-set_serial", "2",
        "-sha256", "-days", "7", "-extfile", d / "root.cnf", "-extensions", "leaf", "-out", d / "relay.pem")


class Wire:
    """Forwards datagrams between the phones and the relay; while muted
    it loses them, as a phone that left its network does."""

    def __init__(self, port, relay):
        self.relay, self.muted = relay, False
        self.front = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.front.bind(("127.0.0.1", port))
        self.selector = selectors.DefaultSelector()
        self.selector.register(self.front, selectors.EVENT_READ)
        self.backs = {}
        threading.Thread(target=self.forward, daemon=True).start()

    def forward(self):
        while True:
            for key, _ in self.selector.select():
                try:
                    data, source = key.fileobj.recvfrom(65536)
                except ConnectionRefusedError:
                    continue  # the relay is down
                if self.muted:
                    continue
                if key.fileobj is not self.front:
                    self.front.sendto(data, key.data)
                    continue
                if source not in self.backs:
                    back = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                    back.connect(("127.0.0.1", self.relay))
                    self.selector.register(back, selectors.EVENT_READ, source)
                    self.backs[source] = back
                try:
                    self.backs[source].send(data)
                except ConnectionRefusedError:
                    pass


class Studio:
    def __init__(self, a):
        self.a, self.dir, self.bin = a, pathlib.Path(a.dir).resolve(), pathlib.Path(a.bin).resolve()
        self.state = self.dir / "remote"
        self.state.mkdir(parents=True, mode=0o700)
        certificates(self.dir, a.host)
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.inner = s.getsockname()[1]
        self.wire = Wire(a.relay, self.inner)
        self.shell = self.relay = self.remote = None
        record = self.dir / "record.jsonl"
        record.write_text("")
        self.shell = self.start("shell", self.bin / "examples/fixture_shell", self.dir / "control.sock", record, 0, 100, 20)
        # a failure from here on would leave the started processes behind
        try:
            self.up()
            self.remote = self.start("remote", self.bin / "marspot-remote", "--dir", self.state, "--control", self.dir / "control.sock",
                                     "--relay", f"127.0.0.1:{self.inner}", env={"MARSPOT_STATE_DIR": str(self.dir)})
            self.registered()
        except BaseException:
            self.stop()
            raise

    def start(self, name, *command, env=None):
        with open(self.dir / f"{name}.log", "ab") as log:
            return subprocess.Popen([str(c) for c in command], stdin=subprocess.DEVNULL, stdout=log, stderr=log, env=env)

    def registered(self):
        for _ in range(600):
            state = self.state / "relay.state"
            if state.exists() and state.read_text().startswith("registered "):
                return
            time.sleep(0.1)
        raise RuntimeError("marspot-remote did not register with the relay")

    def up(self):
        if self.relay is None:
            at = f"127.0.0.1:{self.inner}"
            self.relay = self.start("relay", self.bin / "marspot-relay", "--wt", at, "--ws", at,
                                    "--cert", self.dir / "relay.pem", "--key", self.dir / "relay.key")

    def down(self):
        if self.relay is not None:
            self.relay.kill()
            self.relay.wait()
            self.relay = None

    def finger(self, what):
        if self.a.ios:
            name = {"match": "match", "fail": "nomatch"}[what]
            run("xcrun", "simctl", "spawn", self.a.ios, "notifyutil", "-p", f"com.apple.BiometricKit_Sim.pearl.{name}")
        else:
            # the emulator's sensor matches finger 1, the one enrolled
            run(self.a.adb, "-s", self.a.android, "emu", "finger", "touch", {"match": 1, "fail": 2}[what])
            time.sleep(0.3)
            run(self.a.adb, "-s", self.a.android, "emu", "finger", "remove")

    def answer(self, path):
        command, _, what = path.strip("/").partition("/")
        if command == "pair":
            self.registered()
            return subprocess.run([self.bin / "marspot-remote", "pair", "--dir", self.state, "--relay", f"{self.a.host}:{self.a.relay}"],
                                  check=True, capture_output=True, text=True).stdout.strip()
        if command == "log":
            return "\n".join(re.findall(r" connected \((.+)\)$", (self.dir / "remote.log").read_text(), re.M))
        if command in ("mute", "unmute"):
            self.wire.muted = command == "mute"
        else:
            {"up": self.up, "down": self.down, "finger": lambda: self.finger(what)}[command]()
        return "ok"

    def stop(self):
        for process in (self.remote, self.shell, self.relay):
            if process is not None:
                process.kill()
                process.wait()


def main():
    p = argparse.ArgumentParser()
    for name in ("dir", "host", "bin"):
        p.add_argument(f"--{name}", required=True)
    p.add_argument("--control", type=int, required=True)
    p.add_argument("--relay", type=int, required=True)
    p.add_argument("--ios")
    p.add_argument("--android")
    p.add_argument("--adb")
    studio = Studio(p.parse_args())

    class Control(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            body = studio.answer(self.path).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    server = http.server.HTTPServer(("127.0.0.1", studio.a.control), Control)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    # either way of ending only sets this, so nothing interrupts the stop
    done = threading.Event()
    signal.signal(signal.SIGTERM, lambda *_: done.set())
    threading.Thread(target=lambda: (sys.stdin.read(), done.set()), daemon=True).start()
    print("ready", flush=True)
    while not done.wait(0.5):
        pass
    studio.stop()


main()
