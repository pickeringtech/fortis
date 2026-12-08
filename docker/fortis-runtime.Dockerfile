# ghcr.io/pickeringtech/fortis-runtime: what a Fortis application runs on (docker/README.md). A native build on Alpine is one
# static executable, so this holds only Alpine, its certificate authorities and a user who is not root.
# docker build -f docker/fortis-runtime.Dockerfile -t fortis-runtime docker
FROM alpine:3.25.0@sha256:69447917796609cfd4bc55d0e4989e311549510ca3c5ee4eb768e25dce5f78bc
LABEL org.opencontainers.image.title="Fortis runtime" \
      org.opencontainers.image.description="A small Alpine image to run a Fortis application" \
      org.opencontainers.image.source="https://github.com/pickeringtech/fortis" \
      org.opencontainers.image.documentation="https://fortis.picktech.co.uk/docs/guide/production.html"
RUN apk add --no-cache ca-certificates-bundle \
 && addgroup -g 10001 fortis && adduser -D -H -u 10001 -G fortis -h /data fortis \
 && install -d -o fortis -g fortis -m 700 /data
# The files a program may reach are those under FORTIS_DEV_ROOT (LR 11.6); in production no .env file is read
ENV FORTIS_STAGE=production FORTIS_DEV_ROOT=/data
WORKDIR /data
USER 10001:10001
