#!/usr/bin/env python3
"""Attach a release's downloads to its page: the three archives and SHA256SUMS, all of them or none (downloads.yml).

    python3 -I .github/scripts/attach_downloads.py TAG                refuse unless TAG is a release that has no downloads
    python3 -I .github/scripts/attach_downloads.py TAG FILE...        the same, then attach them

A download never changes: a release that has one file of these names already is refused, and nothing is replaced. The archives
go first and SHA256SUMS last, because install.sh starts from that list: until it is there, the release has no download. Each
upload is tried three times. At the end the release is read again, and only what GitHub then lists counts, each file with the
size and the SHA-256 that were sent.

If that is not all four, those that this run attached are taken off again, the list first. A file is this run's only if this
run began to send it, the workflow's own user uploaded it, and GitHub did not say that the name was taken: anything else may be
someone's own and stays. The last line says what the release then holds, as GitHub lists it, and never that it is empty on this
script's word alone. Both parts have a limit in seconds, UPLOADS and CLEAN_UP, which the job's own limit covers.

It needs GH_TOKEN, with the right to write to the release, and GITHUB_REPOSITORY.
"""
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import time

HOSTS = ("linux-arm64", "linux-x86_64", "macos-arm64")
LIST = "SHA256SUMS"
UPLOADS, CLEAN_UP = 1200, 420
LAST_LOOK = 120         # the part of CLEAN_UP that is kept for reading the release at the very end
USER = "github-actions[bot]"


class Unanswered(Exception):
    """GitHub did not answer within the limit."""


def gh(*args, timeout):
    try:
        r = subprocess.run(["gh", *args], capture_output=True, text=True, timeout=timeout)
        return r.returncode, r.stdout, r.stderr.strip()
    except subprocess.TimeoutExpired:
        return 124, "", f"gh {' '.join(args[:2])} passed its {timeout:.0f} s deadline"


def say(text):
    print(f"attach_downloads: {text}", flush=True)
    return 1


def sha256(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def sums(files):
    """SHA256SUMS of `files`, as sha256sum writes it and install.sh reads it."""
    return "".join(f"{sha256(path)}  {os.path.basename(path)}\n" for path in sorted(files, key=os.path.basename))


class Release:
    def __init__(self, tag, seconds):
        self.tag, self.repo, self.end = tag, os.environ["GITHUB_REPOSITORY"], time.monotonic() + seconds

    def left(self, most):
        """A call's deadline: `most` seconds, or what is left of the limit."""
        seconds = self.end - time.monotonic()
        if seconds < 1:
            raise Unanswered("the time for it ran out")
        return min(most, seconds)

    def wait(self, seconds):
        time.sleep(self.left(seconds))

    def again(self, done, *args, most=60, tries=4):
        """`gh ARGS`, tried again while GitHub fails it: its output, or None if it answers that there is no such thing."""
        for attempt in range(1, tries + 1):
            code, out, err = gh(*args, timeout=self.left(most))
            if code == 0:
                return out
            if "HTTP 404" in err:
                return None
            say(f"{done} (attempt {attempt}): {err[:300]}")
            if attempt < tries:
                self.wait(15 * attempt)
        raise Unanswered(err[:300])

    def assets(self):
        """The release's files as GitHub lists them now, by name, or None when the tag has no published release."""
        out = self.again("the release could not be read", "api", f"repos/{self.repo}/releases/tags/{self.tag}")
        release = json.loads(out) if out is not None else {"draft": True}
        return None if release["draft"] else {a["name"]: a for a in release["assets"]}

    def delete(self, asset):
        # by its number, so that a file which takes the name meanwhile is another one
        self.again(f"{asset['name']} could not be taken off", "api", "--method", "DELETE", f"repos/{self.repo}/releases/assets/{asset['id']}")


def whole(asset, path):
    """Whether GitHub has all of `path`: the state, the size and the SHA-256, which it works out itself (it may list none yet)."""
    return asset["state"] == "uploaded" and asset["size"] == os.path.getsize(path) and asset.get("digest") in (None, f"sha256:{sha256(path)}")


def own(asset):
    return (asset.get("uploader") or {}).get("login") == USER


def send(release, path, taken):
    """Attach one file: whether GitHub has it. `taken` gets its name when GitHub says that the name was taken."""
    name = os.path.basename(path)
    for attempt in range(1, 4):
        code, _, err = gh("release", "upload", release.tag, path, "--repo", release.repo, timeout=release.left(300))
        if code == 0:
            return True
        say(f"{name} was not attached (attempt {attempt}): {err[:300]}")
        if "already exists" in err:
            taken.add(name)
        # GitHub can have stored a file whose upload it failed, or the beginning of one
        there = (release.assets() or {}).get(name)
        if there and whole(there, path):
            return True
        if there and (name in taken or not own(there)):
            taken.add(name)
            return False
        if there:
            release.delete(there)
        if attempt < 3:
            release.wait(20 * attempt)
    return False


def clean_up(tag, tried, taken):
    """Take off what this run attached, the last first: what the release then holds, by GitHub's word."""
    release = Release(tag, CLEAN_UP - LAST_LOOK)
    try:
        there = release.assets() or {}
        for name in reversed(tried):
            if name in there and name not in taken and own(there[name]):
                try:
                    release.delete(there[name])
                except Unanswered as why:
                    say(f"{name} is still there: {why}")            # the others may go all the same
    except Unanswered as why:
        say(f"the release could not be cleaned up: {why}")
    return Release(tag, LAST_LOOK).assets() or {}


def main(argv):
    if not argv or not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", argv[0]):
        return say(f"{argv[0] if argv else 'nothing'} is not a release's tag")
    tag, files = argv[0], argv[1:]
    wanted = [f"fortis-{tag[1:]}-{host}.tar.gz" for host in HOSTS]
    release = Release(tag, UPLOADS)
    try:
        there = release.assets()
    except Unanswered as why:
        return say(f"GitHub does not say what {tag} has, so nothing was attached: {why}")
    if there is None:
        return say(f"{tag} is not a published release")
    held = sorted({*wanted, LIST} & set(there))
    if held:
        return say(f"{tag} has {', '.join(held)} already, and a download never changes")
    if not files:
        print(f"attach_downloads: {tag} is a release without downloads")
        return 0
    if sorted(map(os.path.basename, files)) != wanted:
        return say(f"{tag} needs {', '.join(wanted)}, and was given {', '.join(sorted(map(os.path.basename, files)))}")
    with tempfile.TemporaryDirectory() as folder:
        listed = os.path.join(folder, LIST)
        with open(listed, "w", encoding="utf-8", newline="") as f:
            f.write(sums(files))
        tried, taken = [], set()
        try:
            for path in [*sorted(files), listed]:
                tried.append(os.path.basename(path))
                if not send(release, path, taken):
                    break
            else:
                there = release.assets() or {}
                wrong = [n for n, path in zip(tried, [*sorted(files), listed]) if n not in there or not whole(there[n], path)]
                if not wrong:
                    print(f"attach_downloads: {tag} has its downloads, as GitHub lists them:\n{sums(files)}", end="")
                    return 0
                say(f"GitHub does not list {', '.join(wrong)} as it was sent")
        except Unanswered as why:
            say(f"the downloads are not all attached: {why}")
        try:
            left = clean_up(tag, tried, taken)
        except Unanswered as why:
            return say(f"GitHub DOES NOT SAY WHAT {tag} HOLDS NOW ({why}). Look at its page: {', '.join(tried)} may be there, and this run did not finish them")
    left = sorted(({*wanted, LIST}) & set(left))
    if not left:
        return say(f"{tag} has no download, as GitHub lists it: start the workflow again")
    others = [n for n in left if n in taken]
    mine = [n for n in left if n not in taken]
    return say(f"{tag} IS HALF PUBLISHED. It holds {', '.join(left)}"
               + (f". Take off what this run could not: {', '.join(mine)} (gh release delete-asset {tag} NAME)" if mine else "")
               + (f". Not this run's, and left alone: {', '.join(others)}" if others else ""))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
