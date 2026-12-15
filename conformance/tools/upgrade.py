"""`fortis upgrade [--check]` (X-1373): the newest release in place of this one, for an install that website/src/install.sh
made (installation.py says which installs those are).

It fetches what install.sh fetches for the newest release, from the same addresses and with the same checks: the release's
SHA-256 list from REPOSITORY/releases/latest/download/SHA256SUMS, the one archive for this install's host that the list
names, from REPOSITORY/releases/download/vVERSION/ARCHIVE, over HTTPS alone (a redirection to another scheme is refused),
and the archive's SHA-256 compared with the list's before anything is unpacked. It unpacks the archive beside the version
that runs, refusing a member that would land outside it, checks that its release.json names that version and host and that
its fortisc runs here, and puts its folder in its place. Then it switches HOME/bin/fortis and HOME/bin/fortisc, each by
renaming a new link over the old one, so that each command is there throughout. The previous version stays in its folder,
and the command prints how to go back to it. It runs no script that it downloads: the only program of the download that it
starts is the fortisc executable, once, with `--version`. On any failure the install is left as it was: what was unpacked is
removed and a link already switched is switched back.

`--check` fetches the list alone and says whether a newer version exists. A Fortis that install.sh did not install (a
checkout, a container image, a download unpacked by hand) is refused, with exit status 1 and what to do instead."""
from __future__ import annotations

import fnmatch
import hashlib
import http.client
import os
import re
import shutil
import ssl
import stat
import subprocess
import sys
import tarfile
import tempfile
import urllib.error
import urllib.parse
import urllib.request

import installation

REPOSITORY = "https://github.com/pickeringtech/fortis"
INSTALL = "curl -fsSL https://fortis.picktech.co.uk/install.sh | sh"
SCHEMES = ("https",)        # the schemes that a download and each of its redirections may use
DEADLINE = 30               # seconds to connect, and between reads, as install.sh gives curl
ATTEMPTS = 3                # a download that fails on its way is tried again, as curl --retry 3 does
LIST_BYTES = 1 << 20
HOSTS = ("linux-x86_64", "linux-arm64", "macos-arm64")


class Refused(Exception):
    """Why the upgrade stops; the install is as it was."""


class Redirections(urllib.request.HTTPRedirectHandler):
    """A redirection is followed only to an address whose scheme is in SCHEMES, as curl --proto '=https' follows one."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if urllib.parse.urlsplit(newurl).scheme not in SCHEMES:
            raise Refused(f"{req.full_url} leads to {newurl}, which is not HTTPS")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def opener():
    context = ssl.create_default_context()
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    return urllib.request.build_opener(urllib.request.HTTPSHandler(context=context), Redirections())


def get(url, path):
    """Download `url` into `path` over HTTPS alone, wherever the address leads."""
    if urllib.parse.urlsplit(url).scheme not in SCHEMES:
        raise Refused(f"{url} is not HTTPS")
    why = None
    for _ in range(ATTEMPTS):
        try:
            with opener().open(url, timeout=DEADLINE) as response, open(path, "wb") as out:
                shutil.copyfileobj(response, out)
            return
        except urllib.error.HTTPError as error:
            error.close()
            why = f"{error.code} {error.reason}"
            if error.code < 500:
                break
        except (urllib.error.URLError, http.client.HTTPException, OSError) as error:
            why = str(getattr(error, "reason", None) or error)
    raise Refused(f"could not download {url} ({why})")


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def read_list(text, host):
    """(version, archive, sum) of the one archive for `host` that a release's SHA-256 list names, as install.sh's read_list
    finds it, with the same refusals."""
    found = []
    for line in text.splitlines():
        parts = line.split(None, 1)
        if len(parts) == 2 and fnmatch.fnmatchcase(parts[1].strip(), f"fortis-*-{host}.tar.gz"):
            found.append((parts[0], parts[1].strip()))
    if len(found) > 1:
        raise Refused(f"the release's list has two downloads for {host}")
    if not found:
        raise Refused(f"the release has no download for {host}")
    digest, archive = found[0]
    version = archive[len("fortis-"):len(archive) - len(f"-{host}.tar.gz")]
    if not installation.is_version(version):
        raise Refused(f"the release's list names a version that is none: {version}")
    if not re.fullmatch(r"[0-9a-f]{64}", digest):
        raise Refused("the release's list is damaged. Try again.")
    return version, archive, digest


def is_safe(folder):
    """Whether `folder` is this user's or root's, and nobody else can put a file there or take one away, as install.sh's
    is_safe reads it: what is in it will be run. A sticky folder is safe, and so is one that a group of the user's own may
    change."""
    try:
        st = os.stat(folder)
    except OSError:
        return False
    if not stat.S_ISDIR(st.st_mode) or st.st_uid not in (0, os.getuid()):
        return False
    mode = st.st_mode
    if not mode & 0o022 or mode & stat.S_ISVTX:
        return True
    return not mode & 0o002 and st.st_gid == os.getuid()


def release_text(version, host):
    """A version's release.json as install/archive.py writes it, which install.sh's check_version compares."""
    return f'{{"host": "{host}", "version": "{version}"}}'


def is_release(folder, version, host):
    try:
        with open(os.path.join(folder, "lib", "fortis", "release.json"), encoding="utf-8") as stream:
            return stream.read().rstrip("\n") == release_text(version, host)
    except (OSError, ValueError):
        return False


def check_version(folder, version, host):
    """A version's folder that this run did not make is that version's and nobody else's to change (install.sh's check_version)."""
    if not is_release(folder, version, host):
        raise Refused(f"{folder} is there already, and it is not Fortis {version} for {host}. Move it away, and run fortis upgrade again.")
    if not is_safe(folder):
        raise Refused(f"{folder} belongs to someone else, or others can write to it, so they could change what you run. Delete it, and run fortis upgrade again.")


def ours(inst):
    """The install of install.sh that this Fortis is, and that its bin links to, or why it is refused."""
    where = {
        "checkout": f"this Fortis is a checkout at {inst.root}, which install.sh did not install: update it there with `git pull` and `make`",
        "copy": f"this Fortis at {inst.root} was not installed by install.sh: it is a container image, or a copy of a checkout. "
                f"Use a newer image, or install Fortis with {INSTALL}",
        "download": f"this Fortis is a download at {inst.top}, which install.sh did not install: download the newest from "
                    f"{REPOSITORY}/releases, or install Fortis with {INSTALL}",
    }
    if inst.kind in where:
        raise Refused(where[inst.kind])
    bin_folder = os.path.join(inst.home, "bin")
    for name in installation.COMMANDS:
        linked = installation.linked_version(inst.home, name)
        if linked != inst.version:
            raise Refused(f"{bin_folder}/{name} links to {f'Fortis {linked}' if linked else 'another file'}, not to this Fortis {inst.version}: "
                          f"run {bin_folder}/fortis upgrade")
    if os.path.islink(bin_folder):
        raise Refused(f"{bin_folder} is a link to another folder, where the links would lead nowhere")
    for folder in (inst.home, bin_folder):
        if not is_safe(folder):
            raise Refused(f"{folder} belongs to someone else, or others can write to it, so they could change what you run")
    if inst.host not in HOSTS:
        raise Refused(f"{inst.root}/release.json names no host that has a download: {inst.host}")


def unpack(archive, work, version, host):
    """The archive's folder, unpacked in `work` and checked: its release.json, and that its fortisc runs here."""
    unpacked = os.path.join(work, "unpacked")
    os.mkdir(unpacked)
    try:
        with tarfile.open(archive, "r:gz") as tar:
            tar.extractall(unpacked, filter="data")     # no member outside the folder, no device, no set-user-ID
    except (tarfile.TarError, OSError, EOFError, ValueError) as error:
        raise Refused(f"could not unpack the download ({error}). Nothing was installed.")
    new = os.path.join(unpacked, os.path.basename(archive)[:-len(".tar.gz")])
    if not os.path.isdir(new) or os.path.islink(new) or not is_release(new, version, host):
        raise Refused(f"the download is not Fortis {version} for {host}. Nothing was installed.")
    fortisc = os.path.join(new, "lib", "fortis", "compiler", "target", "release", "fortisc")
    try:
        ran = subprocess.run([fortisc, "--version"], stdin=subprocess.DEVNULL, capture_output=True, timeout=60).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        ran = False
    if not ran:
        raise Refused(f"the download does not run on this computer. Nothing was installed. You can build Fortis from its source instead: {REPOSITORY}#build-it-from-source")
    return new


def place(new, target, work, version, host):
    """Put the version's folder in its place; True if this run put it there. Another run may have put the same there first."""
    mine = os.path.join(work, os.path.basename(work))
    os.rename(new, mine)
    try:
        if os.path.lexists(target):
            raise FileExistsError(target)
        os.rename(mine, target)
        return True
    except OSError as error:
        if not os.path.lexists(target):
            raise Refused(f"could not put Fortis in {target} ({error}). Nothing was installed.")
        check_version(target, version, host)
        return False


def switch(home, version, work):
    """Link HOME/bin/fortis and HOME/bin/fortisc to `version`, each by a new link renamed over the old one, so that the command
    is there throughout; if one cannot be switched, the ones that were are switched back."""
    done = []
    try:
        for name in installation.COMMANDS:
            link = os.path.join(home, "bin", name)
            before = os.readlink(link)
            made = os.path.join(work, name)
            os.symlink(f"../{version}/bin/{name}", made)
            os.replace(made, link)
            done.append((link, before))
    except BaseException as error:              # Ctrl+C too: both commands stay one version
        for link, before in reversed(done):
            made = os.path.join(work, "back")
            try:
                os.symlink(before, made)
                os.replace(made, link)
            except OSError:
                pass
        if not isinstance(error, OSError):
            raise
        raise Refused(f"could not link {os.path.join(home, 'bin')} to Fortis {version} ({error})")


def shown(home, name):
    """HOME/bin/NAME as the person would type it: ~/.fortis/bin/NAME for $HOME/.fortis."""
    me = os.environ.get("HOME", "")
    if me and os.path.realpath(home) == os.path.realpath(os.path.join(me, ".fortis")):
        return f"~/.fortis/bin/{name}"
    return '"' + os.path.join(home, "bin", name) + '"'


def upgrade(inst, check):
    ours(inst)
    home, host = inst.home, inst.host
    try:
        work = tempfile.mkdtemp(prefix=".install.", dir=home)     # named as install.sh names its own
    except OSError as error:
        raise Refused(f"could not write to {home} ({error})")
    put = None
    try:
        listed = os.path.join(work, "SHA256SUMS")
        get(f"{REPOSITORY}/releases/latest/download/SHA256SUMS", listed)
        if os.path.getsize(listed) > LIST_BYTES:
            raise Refused("the release's list is damaged. Try again.")
        with open(listed, encoding="utf-8", errors="replace") as stream:
            version, archive, digest = read_list(stream.read(), host)
        if installation.version_key(version) <= installation.version_key(inst.version):
            newest = "the newest release" if version == inst.version else f"newer than the newest release, {version}"
            print(f"Fortis {inst.version} is {newest}")
            return 0
        if check:
            print(f"Fortis {version} is out, and this is {inst.version}: fortis upgrade installs it")
            return 0
        target = os.path.join(home, version)
        if os.path.lexists(target):
            check_version(target, version, host)
            print(f"Fortis {version} is in {target} already")
        else:
            print(f"Downloading Fortis {version} for {host}")
            url = f"{REPOSITORY}/releases/download/v{version}/{archive}"
            path = os.path.join(work, archive)
            get(url, path)
            got = sha256(path)
            if got != digest:
                raise Refused(f"the download is not the file that the release lists (its SHA-256 is {got}, not {digest}). Nothing was installed. Try again.")
            if place(unpack(path, work, version, host), target, work, version, host):
                put = target
        switch(home, version, work)
        put = None
    finally:
        shutil.rmtree(work, ignore_errors=True)
        if put:
            shutil.rmtree(put, ignore_errors=True)
    links = " && ".join(f"ln -sfn ../{inst.version}/bin/{name} {shown(home, name)}" for name in installation.COMMANDS)
    print(f"Fortis {version} is installed in {os.path.join(home, version)}, and fortis and fortisc are it now.")
    print(f"Fortis {inst.version} stays in {os.path.join(home, inst.version)}. To go back to it:")
    print("")
    print(f"    {links}")
    return 0


def main(argv, root):
    """`fortis upgrade [--check]`."""
    if argv not in ([], ["--check"]):
        sys.stderr.write("usage: fortis upgrade [--check]\n")
        return 2
    old = os.umask(0o022)
    try:
        return upgrade(installation.of(root), argv == ["--check"])
    except Refused as why:
        sys.stderr.write(f"fortis upgrade: {why}\n")
        return 1
    except OSError as error:
        sys.stderr.write(f"fortis upgrade: {error}. Nothing was installed.\n")
        return 1
    finally:
        os.umask(old)
