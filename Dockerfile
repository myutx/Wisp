FROM rust:1-bookworm AS build
WORKDIR /wisp
COPY . .
RUN cargo build --release -p wisp-gallery

FROM debian:bookworm-slim
COPY --from=build /wisp/target/release/wisp-gallery /usr/local/bin/wisp-gallery
RUN mkdir -p /published
USER 10001:10001
ENV WISP_PUBLISHED_DIR=/published WISP_BIND=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/wisp-gallery"]
