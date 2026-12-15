#!/usr/bin/env python3
"""Publish a release's two container images, each as one tag for x86-64 and ARM64 (docker/README.md; images.yml).

    python3 -I docker/publish.py VERSION --revision COMMIT --to REGISTRY/OWNER SAVED...

SAVED are the two files that `docker/check.py --save` wrote, one on each architecture, once the images had passed there. Nothing
is pushed unless both files hold both images, each of its own architecture and labelled with COMMIT, the release's. The images go up first under their architecture's
tag (fortis:1.1.0-amd64, fortis:1.1.0-arm64), and only when all four are there do the tags that people use name them
(fortis:1.1.0). An image that exists is never replaced. A run that stopped half way can be started again, and goes on from what it
had pushed if that is labelled with the same commit; if one of them is not, nothing is pushed. Docker must be logged in to the
registry.
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys

IMAGES = ("fortis", "fortis-runtime")
ARCHITECTURES = ("amd64", "arm64")
REVISION = "org.opencontainers.image.revision"


def docker(*args, timeout=1800, check=True):
    r = subprocess.run(["docker", *args], capture_output=True, text=True, timeout=timeout)
    if check and r.returncode:
        sys.exit(f"publish: docker {' '.join(args)}: exit {r.returncode}\n{r.stderr.strip()[-2000:]}")
    return r


def exists(image):
    """Whether the registry has `image`. Only its answer that there is none counts as none: after any other failure nothing
    may be pushed, because it could replace what is there."""
    r = docker("buildx", "imagetools", "inspect", image, timeout=120, check=False)
    if r.returncode and not re.search(r"not found|manifest unknown|name unknown", r.stderr, re.I):
        sys.exit(f"publish: the registry does not say whether it has {image}: {r.stderr.strip()[-1000:]}")
    return r.returncode == 0


def labels(config):
    """Every value of the revision's label in what the registry says of an image: the image's own, or one for each platform."""
    if not isinstance(config, dict):
        return set()
    own = config.get("Labels")
    return {own[REVISION]} if isinstance(own, dict) and REVISION in own else set().union(*(labels(v) for v in config.values()))


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("version")
    ap.add_argument("saved", nargs="+", metavar="SAVED")
    ap.add_argument("--revision", required=True, metavar="COMMIT", help="the release's commit")
    ap.add_argument("--to", required=True, metavar="REGISTRY/OWNER")
    ap.add_argument("--prefix", default="", help="how docker/check.py named the images, if it was told to")
    a = ap.parse_args(argv)
    if not re.fullmatch(r"\d+\.\d+\.\d+", a.version):
        sys.exit(f"publish: {a.version} is not a release's version")
    if not re.fullmatch(r"[0-9a-f]{40}", a.revision):
        sys.exit(f"publish: {a.revision} is not a commit")
    missing = [image for image in IMAGES if not exists(f"{a.to}/{image}:{a.version}")]
    if not missing:
        print(f"publish: {a.to} has both images of {a.version} already")
        return 0
    for path in a.saved:
        docker("load", "--quiet", "--input", path)
    local = {(i, arch): f"{a.prefix}{i}:{a.version}-{arch}" for i in IMAGES for arch in ARCHITECTURES}
    for (_, arch), name in local.items():
        r = docker("image", "inspect", "--format", f'{{{{.Os}}}}/{{{{.Architecture}}}} {{{{index .Config.Labels "{REVISION}"}}}}', name, check=False)
        if r.stdout.split() != [f"linux/{arch}", a.revision]:
            sys.exit(f"publish: {name} is {r.stdout.strip() or 'not in the files given'}, not linux/{arch} of {a.revision}; nothing is pushed")
    # what an earlier run pushed is looked at before this one pushes anything
    there = {key for key in local if key[0] in missing and exists(f"{a.to}/{key[0]}:{a.version}-{key[1]}")}
    for image, arch in sorted(there):
        to = f"{a.to}/{image}:{a.version}-{arch}"
        found = labels(json.loads(docker("buildx", "imagetools", "inspect", "--format", "{{json .Image}}", to, timeout=120).stdout))
        if found != {a.revision}:
            sys.exit(f"publish: {to} exists and is of {' and '.join(sorted(found)) or 'no commit that it names'}, not of {a.revision}; nothing is pushed")
    for (image, arch), name in local.items():
        to = f"{a.to}/{image}:{a.version}-{arch}"
        if image not in missing or (image, arch) in there:
            print(f"publish: {to} exists already", flush=True)
            continue
        docker("tag", name, to)
        docker("push", "--quiet", to)
        docker("image", "rm", to)
        print(f"publish: {to}", flush=True)
    for image in missing:
        to = f"{a.to}/{image}:{a.version}"
        docker("buildx", "imagetools", "create", "--tag", to, *(f"{to}-{arch}" for arch in ARCHITECTURES))
        print(f"publish: {to}, for {' and '.join(ARCHITECTURES)}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
