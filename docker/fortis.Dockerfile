# ghcr.io/pickeringtech/fortis: the toolchain on Alpine, to check, test and build an application (docker/README.md).
# From the repository's root: docker build -f docker/fortis.Dockerfile -t fortis .
FROM rust:1.100.1-alpine3.24@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915 AS build
RUN apk add --no-cache build-base
WORKDIR /opt/fortis
COPY . .
# how many compilations run at once: Cargo's own choice unless --build-arg gives a number
ARG CARGO_BUILD_JOBS
RUN cargo build --release --locked --manifest-path compiler/Cargo.toml -p fortisc \
 && strip compiler/target/release/fortisc compiler/target/release/fortisd

# the two static executables alone, which a release's archives for Linux hold as well (install/archive.py)
FROM scratch AS binaries
COPY --from=build /opt/fortis/compiler/target/release/fortisc /opt/fortis/compiler/target/release/fortisd /

FROM rust:1.100.1-alpine3.24@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915
LABEL org.opencontainers.image.title="Fortis" \
      org.opencontainers.image.description="The Fortis toolchain, to check, test and build an application" \
      org.opencontainers.image.source="https://github.com/pickeringtech/fortis" \
      org.opencontainers.image.documentation="https://fortis.picktech.co.uk/docs/guide/production.html"
# a native build links with the C compiler; the `fortis` command is Python
RUN apk add --no-cache build-base python3
WORKDIR /opt/fortis
COPY . .
COPY --from=build /opt/fortis/compiler/target/release/fortisc /opt/fortis/compiler/target/release/fortisd compiler/target/release/
# Rust is found through RUSTUP_HOME, or through the home directory where a build clears its environment
RUN ln -s /opt/fortis/bin/fortis /opt/fortis/compiler/target/release/fortisc /usr/local/bin/ && ln -s /usr/local/rustup /root/.rustup
# Build the runtimes once here, the plain one and the one a web service with a database links, so that an application's
# own build does not
RUN fortis build examples/01_hello.ft --out /tmp/hello && /tmp/hello \
 && fortis build examples/showcase/v0.5.0-shop --out /tmp/shop \
 && rm /tmp/hello /tmp/shop
WORKDIR /app
