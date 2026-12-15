# Test and build the service with the Fortis toolchain, then keep only the program.
FROM ghcr.io/pickeringtech/fortis:1.1.0 AS build
COPY . /app
RUN fortis test /app && fortis build /app --out /server

FROM ghcr.io/pickeringtech/fortis-runtime:1.1.0
COPY --from=build /server /server
ENV APP__ADDRESS=0.0.0.0
EXPOSE 8080
CMD ["/server"]
