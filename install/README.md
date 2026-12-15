# install: Fortis without compiling it

From v1.1.0 each release has three downloads, on its page at https://github.com/pickeringtech/fortis/releases:

| Download | For |
|---|---|
| `fortis-VERSION-linux-x86_64.tar.gz` | Linux on x86-64, any distribution |
| `fortis-VERSION-linux-arm64.tar.gz` | Linux on ARM64, any distribution |
| `fortis-VERSION-macos-arm64.tar.gz` | macOS 11 or later on Apple silicon |

`SHA256SUMS`, beside them, lists their SHA-256 sums.

**What the sums protect against, and what they do not.** They show that a download is damaged: cut short, or changed on its way or on
your disk. They do not show who made it, because the list comes from the same page of the same release as the archives. Someone
who could replace an archive there could replace its sum as well. So what you trust is GitHub, over HTTPS, and the account
`pickeringtech` on it. The releases are not signed yet. If you need more than that, build Fortis
[from its source](../README.md#build-it-from-source), which you can read.

## What you need

- **Python 3.12 or later** for the `fortis` command. Debian 13, Ubuntu 24.04, Fedora and Alpine package it
  as `python3`. macOS's own is older: `brew install python`, or python.org.
- **Rust**, from https://rustup.rs, **and a C compiler**, only to make native executables with `fortis build`. Without them it
  says what is missing (`E-INT-003`), and every other command works.
- Nothing for `fortisc`, the compiler itself, which checks, tests and runs programs without Python.

No command needs a network.

## With the script

```sh
curl -fsSL https://fortis.picktech.co.uk/install.sh | sh
```

or, without curl, `wget -qO- https://fortis.picktech.co.uk/install.sh | sh`. The script is
[website/src/install.sh](../website/src/install.sh), which you can read first. It

1. finds the download for your computer, and says so if there is none;
2. downloads it and `SHA256SUMS` from the release's page, over HTTPS alone, and compares them before it unpacks anything;
3. unpacks it into `~/.fortis/VERSION`, and links `~/.fortis/bin/fortis` and `~/.fortis/bin/fortisc` to it;
4. prints the line to add to your shell's profile, if `~/.fortis/bin` is not on your `PATH`;
5. for bash (with bash-completion) and fish, writes a file where the shell finds completions for `fortis`, which asks
   `fortis completions` for them, so that they are always those of the Fortis on your `PATH`; for zsh, prints the line to add.

It needs no `sudo`, edits no profile, and stops rather than replace a file that it did not install. If it stops half way, it
leaves nothing behind. It also stops if another user owns the folder it installs into, or can write there. For a newer release, run `fortis upgrade`, or the script again: the older one stays in its folder until you delete it.

| Setting | What it does |
|---|---|
| `FORTIS_VERSION=1.1.0` | installs that release, and not the newest; one you have already is used again |
| `FORTIS_HOME=/a/folder` | installs there, and not in `~/.fortis` |

```sh
curl -fsSL https://fortis.picktech.co.uk/install.sh | FORTIS_VERSION=1.1.0 sh
```

`fortis doctor` then checks that the commands are on your `PATH`, and what `fortis build` needs, and says how to fix what is
missing.

`fortis upgrade` installs the newest release in the same way, from the same addresses and with the same checks, beside the one
that you have, and then switches `~/.fortis/bin/fortis` and `~/.fortis/bin/fortisc` to it. The older one stays in its folder,
and the command prints the line that switches back to it. `fortis upgrade --check` only says whether there is a newer release.
It works only on an install of the script: a checkout, a container image or a download unpacked by hand is refused.

To remove Fortis, delete `~/.fortis`, the completion file that it named, and the line in your profile.

## By hand

Download the archive for your computer and `SHA256SUMS` into one folder, then, for Linux on x86-64:

```sh
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf fortis-1.1.0-linux-x86_64.tar.gz
fortis-1.1.0-linux-x86_64/bin/fortis --version
```

On macOS the first line is `shasum -a 256 --check --ignore-missing SHA256SUMS`. A browser there marks what it downloads, and macOS
then refuses to run it: use `curl -LO`, or `xattr -dr com.apple.quarantine` on the unpacked folder.

The folder can stand anywhere, and `bin/fortis` can be linked from anywhere. If you install it for every user of a machine, where
they cannot write, what Fortis keeps between runs goes into each user's `~/.cache/fortis` (`$XDG_CACHE_HOME/fortis`). It runs without
a cache, more slowly, if another user owns that folder or can write to it.

## For maintainers

| File | What it does |
|---|---|
| [archive.py](archive.py) | builds this computer's download: the same commit and tools give the same bytes |
| [check.py](check.py) | runs every command from a download, as someone with no checkout, no Rust and no network would |
| [check_installer.py](check_installer.py) | runs `install.sh` in bare Debian, Alpine and Fedora, with curl and with wget, against good and bad releases |
| [fortis](fortis) | the command in the download's `bin` |
| [DOWNLOAD.md](DOWNLOAD.md) | the download's README |

```sh
python3 -I install/archive.py
python3 -I install/check.py --native --distributions build/downloads/fortis-*.tar.gz
python3 -I install/check_installer.py build/downloads/fortis-*.tar.gz
```

On Linux these need Docker. On macOS the first needs Cargo, the second runs without `--distributions`, and the third does not run; with
`--linux` the first builds the Linux download there, with Docker, and the other two check it as above, in containers alone.

Once a release is out, start the Downloads workflow (`.github/workflows/downloads.yml`) in the public repository with its tag. It does the
above on all three hosts and then attaches the three archives and `SHA256SUMS` to the release, all of them or none. It never replaces a
file. Until it has run, `install.sh` finds no download for the newest release and says so.
