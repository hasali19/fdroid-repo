FROM rust:1-slim-bookworm AS build

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM ubuntu:26.04

ENV DEBIAN_FRONTEND=noninteractive

RUN --mount=type=bind,source=setup.sh,target=/setup.sh \
    bash /setup.sh

VOLUME ["/fdroid"]

WORKDIR /fdroid

EXPOSE 8080

COPY --from=build /src/target/release/fdroid-repo /usr/local/bin/fdroid-repo

CMD ["/usr/local/bin/fdroid-repo"]
