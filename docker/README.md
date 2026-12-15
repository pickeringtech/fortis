# Container images

Two images on Alpine Linux, for x86-64 and, from v1.1.0, for ARM64:

| Image | What it is for | What it holds |
|---|---|---|
| `ghcr.io/pickeringtech/fortis` | to check, test and build an application | `fortis`, `fortisc`, the Rust compiler a native build uses, and a C compiler |
| `ghcr.io/pickeringtech/fortis-runtime` | to run it | Alpine, its certificate authorities and a user who is not root |

A tag is a release, `:1.1.0`, and Docker takes the image of your machine's architecture from it. There is no `latest`, so an application's image never changes its compiler by itself.

## Put an application in a container

[example/](example/) is a whole application, a guest book with a database, and this is its [Dockerfile](example/Dockerfile)
in short:

```dockerfile
FROM ghcr.io/pickeringtech/fortis:1.1.0 AS build
COPY . /app
RUN fortis test /app && fortis build /app --out /server

FROM ghcr.io/pickeringtech/fortis-runtime:1.1.0
COPY --from=build /server /server
CMD ["/server"]
```

```sh
docker build -t guestbook docker/example
docker run -d --read-only --cap-drop ALL -v guestbook:/data -p 8080:8080 guestbook
curl http://localhost:8080/entries
```

- **Listen on every interface.** A service listens on loopback unless `main` passes `run` an `address:`. The example reads
  it from its configuration, and its Dockerfile sets `APP__ADDRESS=0.0.0.0`.
- **Keep data in `/data`.** It is the working directory and the one directory the program's `FileSystem` reaches. Without a
  volume there, the data goes with the container.
- **Give secrets when the container starts**, with `docker run --env-file` or your platform's secrets, never with `ENV` in
  the Dockerfile. The image runs at the production stage, which reads no `.env` file.
- **Stopping is clean.** On `docker stop` a service takes no more requests, finishes those it has and exits with status 0.

The program is one static executable, so it also runs in an image with nothing else in it (`FROM scratch`); one that calls
`https` addresses then needs the certificate authorities copied in.

## What is tested

[check.py](check.py) builds both images and the example from this checkout and runs the example as above:

```sh
python3 -I docker/check.py
```

Alpine's C library, musl, is not one of the platforms every check of a release runs on (they are in
[CONTRIBUTING.md](../CONTRIBUTING.md)). These images have this check, on each architecture.

## For maintainers: publish a release's images

Start the Images workflow (`.github/workflows/images.yml`) in the public repository with the release's tag. It runs the check on an
x86-64 and on an ARM64 machine. When both have passed, [publish.py](publish.py) pushes what passed: first each architecture's
images (`:1.1.0-amd64`, `:1.1.0-arm64`), then the one tag that names them both. If either check fails nothing is pushed, and an image
that exists is never replaced. Each image is labelled with its commit (`org.opencontainers.image.revision`), and what an earlier run
pushed is used only if it is the same.

The same on a machine of your own, which needs only Docker, Git and Python:

```sh
python3 -I docker/check.py --tag 1.1.0 --save build/images.tar.gz
```
