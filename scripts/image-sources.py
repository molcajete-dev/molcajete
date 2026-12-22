#!/usr/bin/env python3
"""Collects the Debian source packages of container images into one archive.

    scripts/image-sources.py --output sources.tar <image>...

Reads the package database of each image, for amd64 and arm64, and downloads
the exact source version of every package from the Debian archive, or from
snapshot.debian.org once the archive has moved on. Fails when one is missing.
Needs docker; runs nothing from the images.
"""

import argparse
import concurrent.futures
import hashlib
import json
import lzma
import re
import subprocess
import tarfile
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

INDEXES = [
    ("https://deb.debian.org/debian", "{suite}"),
    ("https://deb.debian.org/debian", "{suite}-updates"),
    ("https://deb.debian.org/debian-security", "{suite}-security"),
]
SNAPSHOT = "https://snapshot.debian.org"
# GitHub rejects release assets of 2 GiB and more.
MAX_ARCHIVE = 2 * 1024**3


def fetch(url, attempts=5):
    for attempt in range(1, attempts + 1):
        try:
            request = urllib.request.Request(url, headers={"User-Agent": "image-sources"})
            with urllib.request.urlopen(request, timeout=120) as response:
                return response.read()
        except urllib.error.HTTPError as err:
            if err.code == 404 or attempt == attempts:
                raise
        except OSError:
            if attempt == attempts:
                raise
        time.sleep(2**attempt)


def paragraphs(text):
    """Parses Debian control data into one dict per paragraph."""
    for block in re.split(r"\n\s*\n", text):
        fields, name = {}, None
        for line in block.splitlines():
            if line[:1] in (" ", "\t"):
                if name:
                    fields[name] += "\n" + line.strip()
            elif ":" in line:
                name, value = line.split(":", 1)
                fields[name] = value.strip()
        if fields:
            yield fields


def installed_sources(status):
    """Returns {(source, version)} of the installed packages in dpkg's status."""
    found = set()
    for package in paragraphs(status):
        if not package.get("Status", "").endswith(" installed"):
            continue
        source, version = package.get("Source", package["Package"]), package["Version"]
        if match := re.fullmatch(r"(\S+) \((\S+)\)", source):
            source, version = match.groups()
        found.add((source, version))
        # Sources built into the package whose license requires providing them.
        found.update(re.findall(r"(\S+) \(= (\S+)\)", package.get("Built-Using", "")))
    return found


def dpkg_status(image, platform):
    """Copies the package database out of an image without running it."""
    container = subprocess.run(
        ["docker", "create", "--pull", "always", "--quiet", "--platform", platform, image, "true"],
        check=True, capture_output=True, text=True,
    ).stdout.split()[-1]
    try:
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory, "status")
            subprocess.run(
                ["docker", "cp", "--quiet", f"{container}:/var/lib/dpkg/status", str(target)], check=True
            )
            return target.read_text(encoding="utf-8")
    finally:
        subprocess.run(["docker", "rm", container], check=True, capture_output=True)


def archive_index(suite):
    """Returns {(source, version): [(file name, url, algorithm, digest)]}."""
    index = {}
    for base, pattern in INDEXES:
        url = f"{base}/dists/{pattern.format(suite=suite)}/main/source/Sources.xz"
        for source in paragraphs(lzma.decompress(fetch(url)).decode("utf-8")):
            files = []
            for line in source["Checksums-Sha256"].split("\n"):
                if line:
                    digest, _, name = line.split()
                    path = urllib.parse.quote(f"{source['Directory']}/{name}")
                    files.append((name, f"{base}/{path}", "sha256", digest))
            index[source["Package"], source["Version"]] = files
    return index


def snapshot_files(source, version):
    name, number = urllib.parse.quote(source), urllib.parse.quote(version)
    url = f"{SNAPSHOT}/mr/package/{name}/{number}/srcfiles?fileinfo=1"
    info = json.loads(fetch(url))["fileinfo"]
    # The same content can be listed once per archive it was in.
    return [(entries[0]["name"], f"{SNAPSHOT}/file/{digest}", "sha1", digest) for digest, entries in info.items()]


def download(directory, name, url, algorithm, digest):
    data = fetch(url)
    if hashlib.new(algorithm, data).hexdigest() != digest:
        raise SystemExit(f"{url}: {algorithm} mismatch")
    if Path(name).name != name:
        raise SystemExit(f"unexpected file name {name!r}")
    directory.mkdir(parents=True, exist_ok=True)
    (directory / name).write_bytes(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("images", nargs="+")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--platform", action="append", help="default: linux/amd64 and linux/arm64")
    parser.add_argument("--suite", default="trixie")
    args = parser.parse_args()

    manifest, wanted = [], set()
    for image in args.images:
        for platform in args.platform or ["linux/amd64", "linux/arm64"]:
            sources = installed_sources(dpkg_status(image, platform))
            if not sources:
                raise SystemExit(f"{image} ({platform}): no packages found")
            print(f"{image} ({platform}): {len(sources)} source packages")
            manifest.append(f"{image} ({platform})")
            manifest.extend(f"  {source} {version}" for source, version in sorted(sources))
            wanted |= sources

    index = archive_index(args.suite)
    with tempfile.TemporaryDirectory(dir=args.output.resolve().parent) as temporary:
        root = Path(temporary)
        jobs = []
        for source, version in sorted(wanted):
            files = index.get((source, version))
            if files is None:
                print(f"{source} {version}: from {SNAPSHOT}")
                files = snapshot_files(source, version)
            if not any(name.endswith(".dsc") for name, *_ in files):
                raise SystemExit(f"{source} {version}: no source found")
            directory = root / f"{source}_{version.replace(':', '%3a')}"
            jobs.extend((directory, *file) for file in files)
        with concurrent.futures.ThreadPoolExecutor(8) as pool:
            for future in [pool.submit(download, *job) for job in jobs]:
                future.result()
        (root / "MANIFEST.txt").write_text("\n".join(manifest) + "\n", encoding="utf-8")
        # The files are compressed already.
        with tarfile.open(args.output, "w") as archive:
            archive.add(root, arcname=args.output.stem)

    size = args.output.stat().st_size
    print(f"{args.output}: {len(wanted)} source packages, {len(jobs)} files, {size / 1e6:.0f} MB")
    if size >= MAX_ARCHIVE:
        raise SystemExit("the archive is too large for a GitHub release asset")


if __name__ == "__main__":
    main()
