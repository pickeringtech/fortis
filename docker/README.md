# Container images

Two images on Alpine Linux, for x86-64:

| Image | What it is for | What it holds |
|---|---|---|
| `ghcr.io/pickeringtech/fortis` | to check, test and build an application | `fortis`, `fortisc`, the Rust compiler a native build uses, and a C compiler |
| `ghcr.io/pickeringtech/fortis-runtime` | to run it | Alpine, its certificate authorities and a user who is not root |

A tag is a release: `:1.0.1`. There is no `latest`, so an application's image never changes its compiler by itself.

## Put an application in a container

[example/](example/) is a whole application, a guest book with a database, and this is its [Dockerfile](example/Dockerfile)
in short:

```dockerfile
FROM ghcr.io/pickeringtech/fortis:1.0.1 AS build
COPY . /app
RUN fortis test /app && fortis build /app --out /server

FROM ghcr.io/pickeringtech/fortis-runtime:1.0.1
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
[CONTRIBUTING.md](../CONTRIBUTING.md)). These images have this check. An image for ARM64 is planned.
