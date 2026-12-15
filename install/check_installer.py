#!/usr/bin/env python3
"""install.sh, checked where a newcomer runs it (install/README.md): the script as the website serves it, unchanged, in bare containers.

    python3 -I install/check_installer.py ARCHIVE [--only DISTRIBUTION-TOOL]...

A container on no network answers on 127.0.0.1 as github.com does, with redirections, over HTTPS with a certificate made for this
run. Beside it, sharing only its loopback, are containers of Debian, Alpine and Fedora, each once with curl and once with wget
alone, and an ordinary user with an empty home folder in each. The script meets a release that is not there, one whose archive
stops half way, one whose archive was changed and one that leads to plain HTTP, and must leave nothing behind; then a good one,
which it installs; the same again; and a file of the user's own in its way. Docker and openssl are needed on the host.
"""
from __future__ import annotations

import argparse
import hashlib
import http.server
import os
import re
import shutil
import ssl
import subprocess
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(os.path.dirname(HERE), "website", "src", "install.sh")
NAMES = ("github.com", "release-assets.githubusercontent.com")
TRUST = {"debian": "cp /ca.pem /usr/local/share/ca-certificates/check.crt && update-ca-certificates",
         "alpine": "cp /ca.pem /usr/local/share/ca-certificates/check.crt && update-ca-certificates",
         "fedora": "cp /ca.pem /etc/pki/ca-trust/source/anchors/check.pem && update-ca-trust"}
# how each distribution comes to have the one tool and not the other
TOOLS = {("debian", "curl"): "apt-get update -qq && apt-get install -qq -y --no-install-recommends ca-certificates curl",
         ("debian", "wget"): "apt-get update -qq && apt-get install -qq -y --no-install-recommends ca-certificates wget",
         ("alpine", "curl"): "apk add --no-cache ca-certificates curl && rm /usr/bin/wget",
         ("alpine", "wget"): "apk add --no-cache ca-certificates",
         ("fedora", "curl"): "command -v tar gzip || dnf install -q -y tar gzip",
         ("fedora", "wget"): "dnf install -q -y wget tar gzip && rm /usr/bin/curl"}
failures = []


def expect(what, ok, seen=""):
    print(f"{'ok  ' if ok else 'FAIL'} {what}{'' if ok else f': {seen}'}", flush=True)
    if not ok:
        failures.append(what)


def serve(archive):
    """In the server's container: GitHub's addresses for one release, and /mode, which says how the release is today."""
    name = os.path.basename(archive)
    version = re.match(r"fortis-([\d.]+)-", name).group(1)
    with open(archive, "rb") as f:
        good = f.read()
    sums = f"{hashlib.sha256(good).hexdigest()}  {name}\n{'0' * 64}  fortis-{version}-other.tar.gz\n".encode()
    releases = "/pickeringtech/fortis/releases"
    mode = ["good"]

    class Answer(http.server.BaseHTTPRequestHandler):
        def send(self, status, body=b"", declared=None, **headers):
            self.send_response(status)
            self.send_header("Content-Length", str(len(body) if declared is None else declared))
            for k, v in headers.items():
                self.send_header(k, v)
            self.end_headers()
            self.wfile.write(body)
            self.close_connection = True

        def do_GET(self):
            path, secure = self.path, isinstance(self.connection, ssl.SSLSocket)
            if path.startswith("/mode/"):
                mode[0] = path.split("/")[2]
                return self.send(200)
            print(f"{mode[0]} {'https' if secure else 'http'} {path}", flush=True)
            if mode[0] == "missing":
                return self.send(404, b"Not Found")
            if path == f"{releases}/latest/download/SHA256SUMS":
                return self.send(302, Location=f"https://github.com{releases}/download/v{version}/SHA256SUMS")
            if path.startswith(f"{releases}/download/v{version}/"):
                scheme = "http" if mode[0] == "plain" else "https"
                return self.send(302, Location=f"{scheme}://release-assets.githubusercontent.com/{path.rsplit('/', 1)[1]}")
            if path == "/SHA256SUMS":
                return self.send(200, sums)
            if path == f"/{name}":
                if mode[0] == "truncated":
                    return self.send(200, good[:len(good) // 2], declared=len(good))
                return self.send(200, good[:-9] + bytes([good[-9] ^ 1]) + good[-8:] if mode[0] == "tampered" else good)
            return self.send(404, b"Not Found")

        def log_message(self, *a):
            pass

    plain = http.server.ThreadingHTTPServer(("127.0.0.1", 80), Answer)
    secure = http.server.ThreadingHTTPServer(("127.0.0.1", 443), Answer)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain("/tls/server.pem", "/tls/server.key")
    secure.socket = context.wrap_socket(secure.socket, server_side=True)
    threading.Thread(target=plain.serve_forever, daemon=True).start()
    print("ready", flush=True)
    secure.serve_forever()


def docker(*args, timeout=300, check=True, given=None):
    r = subprocess.run(["docker", *args], capture_output=True, input=given, timeout=timeout)
    out = (r.stdout + r.stderr).decode("utf-8", "replace")
    if check and r.returncode:
        sys.exit(f"docker {' '.join(args)}: exit {r.returncode}\n{out[-3000:]}")
    return r.returncode, out


def certificate(folder):
    """A certificate authority for this run alone, and the server's certificate by it."""
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=folder, check=True, capture_output=True, timeout=60)
    with open(os.path.join(folder, "names"), "w", encoding="utf-8") as f:
        f.write("subjectAltName=" + ",".join(f"DNS:{n}" for n in NAMES) + "\nbasicConstraints=CA:FALSE\n")
    openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-out", "ca.pem", "-days", "2", "-subj", "/CN=fortis installer check",
            "-addext", "keyUsage=critical,keyCertSign")
    openssl("req", "-newkey", "rsa:2048", "-nodes", "-keyout", "server.key", "-out", "server.csr", "-subj", f"/CN={NAMES[0]}")
    openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "2", "-extfile", "names", "-out", "server.pem")
    os.chmod(os.path.join(folder, "server.key"), 0o644)      # read by the server's container, whose user is another


class Place:
    """One container with one tool, and what its user does there."""

    def __init__(self, name, server, label):
        self.name, self.server, self.label = name, server, label

    def mode(self, mode):
        docker("exec", self.server, "python3", "-c", f"import urllib.request; urllib.request.urlopen('http://127.0.0.1/mode/{mode}', timeout=5)")

    def sh(self, line, given=None):
        # a pipe, as in `curl … | sh`: the script's standard input is the script
        return docker("exec", *(["-i"] if given else []), self.name, "sh", "-c", line, check=False, given=given)

    def install(self, settings=""):
        with open(SCRIPT, "rb") as f:
            return self.sh(f"{settings} sh", given=f.read())

    def check(self, version):
        home = lambda: self.sh("ls -A ~")[1].split()
        for mode, says in (("missing", "could not download"), ("truncated", "Nothing was installed"), ("tampered", "is not the file that the release lists"), ("plain", "could not download")):
            self.mode(mode)
            code, out = self.install()
            expect(f"{self.label}: a release that is {mode} installs nothing and says so", code == 1 and says in out and home() == [], (code, out[-600:], home()))
        self.mode("good")
        code, out = self.install()
        expect(f"{self.label}: a good release is installed", code == 0 and f"Fortis {version} is installed in " in out and home() == [".fortis"], (code, out[-1500:], home()))
        expect(f"{self.label}: it prints the line for the profile", '    export PATH="$HOME/.fortis/bin:$PATH"\n' in out, out[-1500:])
        python = self.sh("command -v python3")[0] == 0
        expect(f"{self.label}: it says that Python is missing, where it is", ("needs Python 3.12" in out) != python, out[-1500:])
        code, out = self.sh("ls -A ~/.fortis ~/.fortis/bin && readlink ~/.fortis/bin/fortis")
        expect(f"{self.label}: the version's folder and the links are all there is", out.split()[1:] == [version, "bin", "", "/home/you/.fortis/bin:", "fortis", "fortisc", f"../{version}/bin/fortis"]
               or sorted(re.findall(r"^[\w.]+$", out, re.M)) == sorted([version, "bin", "fortis", "fortisc"]), out)
        code, out = self.sh('PATH="$HOME/.fortis/bin:$PATH"; cd ~ && fortisc --version && fortisc check ~/.fortis/*/lib/fortis/examples/01_hello.ft')
        expect(f"{self.label}: it works", code == 0 and version in out, (code, out[-600:]))
        code, out = self.install(f"FORTIS_VERSION=v{version}")
        expect(f"{self.label}: the same again changes nothing", code == 0 and "already" in out, (code, out[-600:]))
        code, out = self.install(f'FORTIS_HOME="/home/you/an other" FORTIS_VERSION={version}')
        expect(f"{self.label}: FORTIS_HOME", code == 0 and 'export PATH="/home/you/an other/bin:$PATH"' in out and self.sh('"/home/you/an other/bin/fortisc" --version')[0] == 0, (code, out[-600:]))
        self.sh("rm ~/.fortis/bin/fortis && echo mine > ~/.fortis/bin/fortis")
        code, out = self.install()
        expect(f"{self.label}: a file of the user's own is left alone", code == 1 and "did not make it" in out and self.sh("cat ~/.fortis/bin/fortis")[1] == "mine\n", (code, out[-600:]))


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("archive")
    ap.add_argument("--serve", action="store_true", help=argparse.SUPPRESS)
    ap.add_argument("--prefix", default="fortis-installer-", help="how the containers and their images are named while the check runs")
    ap.add_argument("--only", action="append", choices=[f"{d}-{t}" for d, t in TOOLS], help="one of the places alone, such as alpine-wget")
    a = ap.parse_args(argv)
    if a.serve:
        return serve(a.archive)
    sys.path.insert(0, HERE)
    from check import DISTRIBUTIONS
    version = re.match(r"fortis-([\d.]+)-", os.path.basename(a.archive)).group(1)
    folder = tempfile.mkdtemp(prefix="fortis-installer-")
    server, images, containers = f"{a.prefix}server", [], []
    limits = ["--cap-drop", "ALL", "--security-opt", "no-new-privileges"]

    def image(name, text):
        with open(os.path.join(folder, "Dockerfile"), "w", encoding="utf-8") as f:
            f.write(text)
        with open(os.path.join(folder, ".dockerignore"), "w", encoding="utf-8") as f:
            f.write("*\n!ca.pem\n")
        docker("build", "--quiet", "-t", name, folder, timeout=900)
        images.append(name)
    try:
        certificate(folder)
        image(server, f"FROM {DISTRIBUTIONS['alpine'][0]}\nRUN apk add --no-cache python3\n")
        hosts = [x for n in NAMES for x in ("--add-host", f"{n}:127.0.0.1")]
        name = os.path.basename(a.archive)
        containers.append(server)
        docker("run", "-d", "--name", server, "--network", "none", *hosts, *limits, "--user", "12345:12345", "--sysctl", "net.ipv4.ip_unprivileged_port_start=0",
               "-v", f"{folder}/server.pem:/tls/server.pem:ro", "-v", f"{folder}/server.key:/tls/server.key:ro", "-v", f"{os.path.abspath(__file__)}:/serve.py:ro",
               "-v", f"{os.path.abspath(a.archive)}:/{name}:ro", server, "python3", "-I", "/serve.py", "--serve", f"/{name}")
        deadline = time.monotonic() + 30
        while "ready" not in docker("logs", server)[1]:
            if time.monotonic() > deadline:
                sys.exit("the server did not start in 30 s:\n" + docker("logs", server)[1])
            time.sleep(0.2)
        for (distribution, tool), how in TOOLS.items():
            if a.only and f"{distribution}-{tool}" not in a.only:
                continue
            place = f"{a.prefix}{distribution}-{tool}"
            image(place, f"FROM {DISTRIBUTIONS[distribution][0]}\nRUN {how}\nCOPY ca.pem /ca.pem\nRUN {TRUST[distribution]}\n"
                         "RUN mkdir -p /home/you && chown 12345:12345 /home/you\nENV HOME=/home/you\n")
            containers.append(place)
            docker("run", "-d", "--init", "--name", place, "--network", f"container:{server}", *limits, "--user", "12345:12345", place, "sleep", "1800")
            here = Place(place, server, f"{distribution}, {tool}")
            other = "curl" if tool == "wget" else "wget"
            expect(f"{here.label}: there is no {other}", here.sh(f"command -v {other}")[0] != 0)
            here.check(version)
            docker("rm", "-f", place)
    finally:
        for c in containers:
            docker("rm", "-f", c, check=False)
        for i in images:
            docker("image", "rm", i, check=False)
        shutil.rmtree(folder, ignore_errors=True)
    print(f"installer check: {'FAIL, ' + str(len(failures)) if failures else 'OK'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
