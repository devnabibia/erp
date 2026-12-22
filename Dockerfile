# Build:  docker build -t erp-rs .      Run:  docker run -p 3000:3000 -e DATABASE_URL=postgres://... -e ADMIN_PASSWORD=... erp-rs
FROM rust:1-bookworm AS build
WORKDIR /app
COPY . .
RUN cargo build --release

FROM debian:bookworm-slim
RUN useradd -r -u 10001 erp
COPY --from=build /app/target/release/erp /usr/local/bin/erp
USER erp
ENV BIND=0.0.0.0:3000
EXPOSE 3000
CMD ["erp"]
