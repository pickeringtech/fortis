# starter

A web service in [Fortis](https://fortis.picktech.co.uk). It keeps notes in memory and serves them as JSON. The service is
`src/main.ft`, and the errors it exports are in `src/errors.ft`.

```sh
fortis test .
fortis run .
```

Then, in another terminal:

```sh
curl -H 'Content-Type: application/json' -d '{"text": "Buy milk"}' localhost:8080/notes
curl localhost:8080/notes/1
curl localhost:8080/health
```

Or in a container:

```sh
docker build -t notes .
docker run --rm -p 8080:8080 notes
```

[Build a web service](https://fortis.picktech.co.uk/docs/guide/web-service.html) explains each part. [AGENTS.md](AGENTS.md) tells an
AI agent how to work here and what this package is.
