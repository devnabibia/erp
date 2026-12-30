# Build the React frontend
FROM node:22-alpine AS frontend
WORKDIR /app/frontend
COPY frontend/package*.json ./
RUN npm ci
COPY frontend/ ./
RUN chmod +x node_modules/.bin/* && npm run build

# Build the Rust API
FROM rust:1.85-bookworm AS backend
WORKDIR /app/backend
COPY backend/Cargo.toml backend/Cargo.lock ./
COPY backend/src ./src
RUN cargo build --release

# Runtime image
FROM debian:bookworm-slim
WORKDIR /app/backend
COPY --from=backend /app/backend/target/release/supermarket-erp /usr/local/bin/supermarket-erp
COPY --from=frontend /app/frontend/dist /app/frontend/dist
ENV BIND=0.0.0.0:10000
EXPOSE 10000
CMD ["/usr/local/bin/supermarket-erp"]
