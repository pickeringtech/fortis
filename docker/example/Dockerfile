# The guest book in a container: built and tested with the toolchain, then run on an image that holds nothing but the program.
ARG FORTIS=ghcr.io/pickeringtech/fortis:1.1.0
ARG RUNTIME=ghcr.io/pickeringtech/fortis-runtime:1.1.0

FROM ${FORTIS} AS build
COPY . /app
RUN fortis test /app && fortis build /app --out /server

FROM ${RUNTIME}
COPY --from=build /server /server
ENV APP__ADDRESS=0.0.0.0
EXPOSE 8080
CMD ["/server"]
