#!/bin/sh
# Installs Fortis for you alone, without sudo:
#
#     curl -fsSL https://fortis.picktech.co.uk/install.sh | sh
#
# It downloads a release for this computer from https://github.com/pickeringtech/fortis/releases, checks it against the
# release's SHA-256 list, unpacks it into ~/.fortis/VERSION and links ~/.fortis/bin/fortis and ~/.fortis/bin/fortisc to it. For
# bash and fish it also writes one file where that shell finds completions, which asks `fortis completions` for them. It changes
# nothing else: it edits no shell profile, and it stops rather than replace a file that it did not install.
#
#     FORTIS_VERSION    the release to install, such as 1.1.0 (the newest unless you set it)
#     FORTIS_HOME       the folder to install into (~/.fortis unless you set it)
#
# To remove Fortis: rm -rf ~/.fortis
#
# Everything below is in functions, and the last line starts them, so a copy of this script that was cut short does nothing.

repository=https://github.com/pickeringtech/fortis
source_way="You can build Fortis from its source instead: $repository#build-it-from-source"

say() {
  printf '%s\n' "$*"
}

stop() {
  printf 'install: %s\n' "$*" >&2
  exit 1
}

# the name of this computer's download
find_host() {
  system=$(uname -s)
  machine=$(uname -m)
  # a shell that Rosetta translates says x86_64 on Apple silicon
  if [ "$system $machine" = "Darwin x86_64" ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" = 1 ]; then
    machine=arm64
  fi
  case "$system $machine" in
    "Linux x86_64" | "Linux amd64") host=linux-x86_64 ;;
    "Linux aarch64" | "Linux arm64") host=linux-arm64 ;;
    "Darwin arm64") host=macos-arm64 ;;
    *) stop "there is no download for $system on $machine, only for Linux on x86-64 and ARM64 and for macOS on Apple silicon. $source_way" ;;
  esac
}

# whether $1 is a release's number, such as 1.1.0: it becomes a part of addresses and of file names
is_version() {
  case $1 in
    *[!0-9.]* | .* | *. | *..* | *.*.*.*) return 1 ;;
    *.*.*) return 0 ;;
    *) return 1 ;;
  esac
}

# whether $1 is a link that this script made: to the command in a version's folder beside bin
is_ours() {
  [ -L "$1" ] || return 1
  link=$(readlink "$1")
  link_version=${link#../}
  link_version=${link_version%/bin/"${1##*/}"}
  [ "$link" = "../$link_version/bin/${1##*/}" ] && is_version "$link_version"
}

# whether the folder $1 is this user's or root's, and nobody else can put a file there or take one away: what is in it will be run.
# A sticky folder is one where nobody can take another's file away, and a group can be the user's own.
is_safe() (
  set -f
  # the mode, the number of links, the owner and the group
  set -- $(ls -ldn "$1/." 2>/dev/null)
  case ${3:-} in
    0 | "$(id -u)") ;;
    *) exit 1 ;;
  esac
  case $1 in
    d????-??-* | d????????[tT]*) exit 0 ;;
    d????w??-*) [ "$4" = "$(id -u)" ] ;;
    *) exit 1 ;;
  esac
)

# get ADDRESS FILE: over HTTPS alone, wherever the address leads
get() {
  case $1 in
    https://*) ;;
    *) return 1 ;;
  esac
  if command -v curl >/dev/null 2>&1; then
    curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location --retry 3 --connect-timeout 30 --output "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then
    # wget keeps notes of the sites it has seen in the home folder, so it is given another. GNU's tries twenty times unless it
    # is told; busybox's, on Alpine, tries once and knows neither option.
    options=
    case $(HOME=$work XDG_DATA_HOME=$work wget --version 2>/dev/null) in
      "GNU Wget"*) options='--tries=3 --https-only' ;;
    esac
    HOME=$work XDG_DATA_HOME=$work LC_ALL=C wget $options -S -T 30 -O "$2" "$1" >"$work/wget.log" 2>&1 || {
      tail -n 3 "$work/wget.log" >&2
      return 1
    }
    # Wget2, told to stay with HTTPS, fetches nothing from a redirection to plain HTTP, and calls that a success. The others
    # follow it, so the redirections they report are read before what they fetched is used.
    if [ ! -s "$2" ] || grep -i 'location:' "$work/wget.log" | grep -iv 'location:[[:space:]]*https://' | grep -iq 'location:[[:space:]]*[a-z]*:'; then
      say "install: $1 is empty, or leads to an address that is not HTTPS" >&2
      return 1
    fi
    if grep -iq 'certificate validation not implemented' "$work/wget.log"; then
      say "install: this wget does not check whom it talks to. Install curl and try again." >&2
      return 1
    fi
  else
    stop "needs curl or wget to download Fortis"
  fi
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum <"$1" | cut -d ' ' -f 1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 <"$1" | cut -d ' ' -f 1
  else
    stop "needs sha256sum or shasum to check the download"
  fi
}

# the path $1 as the person would type it: below the home folder, ~/ and the rest, and otherwise in single quotes
shown() {
  case $1 in
    "$HOME"/*)
      case ${1#"$HOME"/} in
        *[!A-Za-z0-9._/-]*) ;;
        *)
          printf '~/%s' "${1#"$HOME"/}"
          return
          ;;
      esac
      ;;
  esac
  printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}

# The completions of fortis's commands for the shell in $SHELL. For bash and fish, a file where that shell finds them, which asks
# the fortis on PATH for them when the shell first completes it, so that they are always that Fortis's; it sets completion_file. A
# file of that name that this script did not write is left as it is. For zsh, the line to add.
completions() {
  completion_file=
  [ -n "${HOME:-}" ] || return 0
  case ${SHELL:-} in
    */bash)
      file=${BASH_COMPLETION_USER_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/bash-completion}/completions/fortis
      line='eval "$(fortis completions bash 2>/dev/null)"'
      ;;
    */fish)
      file=${XDG_CONFIG_HOME:-$HOME/.config}/fish/completions/fortis.fish
      line='fortis completions fish 2>/dev/null | source'
      ;;
    */zsh)
      say ""
      say "To complete fortis's commands in zsh, add this line to ~/.zshrc, after compinit:"
      say ""
      say '    eval "$(fortis completions zsh)"'
      return 0
      ;;
    *) return 0 ;;
  esac
  text="# Fortis's install.sh wrote this file: the completions of the fortis on your PATH
$line"
  if [ -e "$file" ] || [ -L "$file" ]; then
    if [ ! -L "$file" ] && [ "$(cat "$file" 2>/dev/null)" = "$text" ]; then
      completion_file=$file
    else
      say ""
      say "$(shown "$file") is there already, and this script did not write it, so it is left as it is. fortis completions ${SHELL##*/} prints the completions."
    fi
    return 0
  fi
  if mkdir -p "${file%/*}" 2>/dev/null && printf '%s\n' "$text" >"$work/completions" && mv -f "$work/completions" "$file" 2>/dev/null; then
    completion_file=$file
  else
    say ""
    say "Could not write $(shown "$file"). fortis completions ${SHELL##*/} prints the completions."
    return 0
  fi
  case $SHELL in
    */bash)
      for loader in /usr/share/bash-completion/bash_completion /usr/local/share/bash-completion/bash_completion /opt/homebrew/share/bash-completion/bash_completion; do
        [ ! -f "$loader" ] || return 0
      done
      say ""
      say "To complete fortis's commands in bash, which has no bash-completion here to load them, add this line to ~/.bashrc:"
      say ""
      say "    . $(shown "$file")"
      ;;
  esac
}

# nothing of an installation that did not finish stays behind
clean() {
  [ -z "${work:-}" ] || rm -rf "$work"
  if [ "${made_home:-}" = yes ]; then
    rmdir "$home/bin" "$home" 2>/dev/null || true
  fi
}

# find the release's archive for this host in its SHA-256 list: sets version, archive and sum
read_list() {
  version=
  while read -r a_sum a_name; do
    case $a_name in
      fortis-*-"$host".tar.gz) ;;
      *) continue ;;
    esac
    [ -z "$version" ] || stop "the release's list has two downloads for $host"
    version=${a_name#fortis-}
    version=${version%-"$host".tar.gz}
    archive=$a_name
    sum=$a_sum
  done <"$work/SHA256SUMS"
  [ -n "$version" ] || stop "the release has no download for $host. $source_way"
  is_version "$version" || stop "the release's list names a version that is none: $version"
  [ -z "$wanted" ] || [ "$version" = "$wanted" ] || stop "the list of release $wanted names $version"
  case $sum in
    *[!0-9a-f]*) stop "the release's list is damaged. Try again." ;;
  esac
  [ ${#sum} -eq 64 ] || stop "the release's list is damaged. Try again."
}

# download, check and unpack the archive, and put it in its place as the last step
fetch_version() {
  say "Downloading Fortis $version for $host"
  get "$repository/releases/download/v$version/$archive" "$work/$archive" || stop "could not download $repository/releases/download/v$version/$archive. Nothing was installed."
  got=$(sha256 "$work/$archive")
  [ "$got" = "$sum" ] || stop "the download is not the file that the release lists (its SHA-256 is $got, not $sum). Nothing was installed. Try again."
  mkdir "$work/unpacked"
  tar -x -z -o -f "$work/$archive" -C "$work/unpacked" || stop "could not unpack the download. Nothing was installed."
  new=$work/unpacked/${archive%.tar.gz}
  "$new/bin/fortisc" --version >/dev/null || stop "the download does not run on this computer. Nothing was installed. $source_way"
  # Another run of this script may be as far as this one. mv fails if the folder appears just then, and puts this one inside it
  # if it appeared just before. So this one goes by a name that no other run has, and is taken out again if it went there.
  mine=${work##*/}
  mv "$new" "$work/$mine"
  if mv "$work/$mine" "$home/$version" 2>"$work/mv.log" && [ ! -d "$home/$version/$mine" ]; then
    return
  fi
  rm -rf "${home:?}/$version/$mine"
  [ -d "$home/$version" ] || stop "could not put Fortis in $home/$version: $(cat "$work/mv.log"). Nothing was installed."
  check_version
}

# the version's folder, when this run did not make it, is that version's and nobody else's to change
check_version() {
  [ "$(cat "$home/$version/lib/fortis/release.json" 2>/dev/null)" = "{\"host\": \"$host\", \"version\": \"$version\"}" ] ||
    stop "$home/$version is there already, and it is not Fortis $version for $host. Move it away, or set FORTIS_HOME to another folder."
  is_safe "$home/$version" || stop "$home/$version belongs to someone else, or others can write to it, so they could change what you run. Delete it, or set FORTIS_HOME to another folder."
  say "Fortis $version is in $home/$version already"
}

main() {
  set -eu
  umask 022
  work=
  made_home=
  find_host

  wanted=${FORTIS_VERSION:-}
  wanted=${wanted#v}
  [ -z "$wanted" ] || is_version "$wanted" || stop "FORTIS_VERSION is a release's number, such as 1.1.0, not $wanted"
  if [ -n "${FORTIS_HOME:-}" ]; then
    home=${FORTIS_HOME%/}
    case $home in
      *[:\"\$\`\\]* | *'
'*) stop "FORTIS_HOME goes into your PATH, so it cannot hold a colon, a quote, a dollar, a backslash or a new line" ;;
      /*) ;;
      *) stop "FORTIS_HOME is a whole path, which starts with /, not $FORTIS_HOME" ;;
    esac
    path_line="export PATH=\"$home/bin:\$PATH\""
  else
    [ -n "${HOME:-}" ] || stop "HOME is not set. Set FORTIS_HOME to the folder to install into."
    home=$HOME/.fortis
    path_line='export PATH="$HOME/.fortis/bin:$PATH"'
  fi
  case ${SHELL:-} in
    */fish) path_line="fish_add_path \"$home/bin\"" ;;
  esac

  # what is in the way is found before anything is downloaded
  [ ! -L "$home/bin" ] || stop "$home/bin is a link to another folder, where this script's own links would lead nowhere. Set FORTIS_HOME to another folder."
  for folder in "$home" "$home/bin"; do
    [ ! -d "$folder" ] || is_safe "$folder" || stop "$folder belongs to someone else, or others can write to it, so they could change what you run. Set FORTIS_HOME to a folder of your own."
  done
  for command in fortis fortisc; do
    if [ -e "$home/bin/$command" ] || [ -L "$home/bin/$command" ]; then
      is_ours "$home/bin/$command" || stop "$home/bin/$command is there already, and this script did not make it. Move it away, or set FORTIS_HOME to another folder."
    fi
  done

  trap clean EXIT
  trap 'exit 129' HUP
  trap 'exit 130' INT
  trap 'exit 143' TERM
  [ -d "$home" ] || made_home=yes
  mkdir -p "$home/bin" || stop "could not make $home/bin"
  work=$(mktemp -d "$home/.install.XXXXXX") || stop "could not write to $home"

  if [ -n "$wanted" ]; then
    list=$repository/releases/download/v$wanted/SHA256SUMS
  else
    list=$repository/releases/latest/download/SHA256SUMS
  fi
  get "$list" "$work/SHA256SUMS" || stop "could not download $list. Releases have downloads from 1.1.0 on, a little after they are published: see $repository/releases"
  read_list

  if [ -e "$home/$version" ] || [ -L "$home/$version" ]; then
    check_version
  else
    fetch_version
  fi
  # a run that failed beside this one may have taken the empty folder away
  mkdir -p "$home/bin"
  for command in fortis fortisc; do
    # made aside and renamed, so that the command is there throughout
    ln -s "../$version/bin/$command" "$work/$command"
    mv -f "$work/$command" "$home/bin/$command"
  done
  made_home=

  say "Fortis $version is installed in $home/$version"
  "$home/bin/fortis" --version >/dev/null 2>&1 || say "It needs Python 3.12 or later, which is not on your PATH yet: https://www.python.org/downloads/"
  case :${PATH:-}: in
    *:"$home/bin":*) ;;
    *)
      say ""
      say "To use it, add this line to your shell's profile and open a new terminal:"
      say ""
      say "    $path_line"
      ;;
  esac
  completions
  say ""
  say "To make native executables (fortis build) you also need Rust, from https://rustup.rs, and a C compiler: fortis doctor says whether you have them."
  if [ -n "${FORTIS_HOME:-}" ]; then
    say "To remove Fortis: rm -rf \"$home/$version\" \"$home/bin/fortis\" \"$home/bin/fortisc\"${completion_file:+ $(shown "$completion_file")}"
  else
    say "To remove Fortis: rm -rf ~/.fortis${completion_file:+ $(shown "$completion_file")}"
  fi
  say "Start with your first web service, in ten minutes: https://fortis.picktech.co.uk/docs/guide/first-service.html"
}

main
