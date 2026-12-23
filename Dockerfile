# syntax=docker/dockerfile:1

# --- Compilación -------------------------------------------------------------
FROM rust:1-slim-bookworm AS builder
WORKDIR /src

# Primero solo los manifiestos, con fuentes vacías: las dependencias quedan en su
# propia capa y no se recompilan mientras no cambie Cargo.lock.
COPY Cargo.toml Cargo.lock ./
COPY crates/rv32-core/Cargo.toml crates/rv32-core/
COPY crates/rv32-server/Cargo.toml crates/rv32-server/
RUN mkdir -p crates/rv32-core/src crates/rv32-server/src \
    && touch crates/rv32-core/src/lib.rs crates/rv32-server/src/lib.rs \
    && echo 'fn main() {}' > crates/rv32-server/src/main.rs \
    && cargo build --release --locked

COPY crates crates
COPY web web
# COPY conserva las fechas del contexto: sin este touch, cargo podría dar por
# buenos los objetos compilados a partir de las fuentes vacías.
RUN find crates web -type f -exec touch {} + \
    && cargo build --release --locked

# --- Ejecución ---------------------------------------------------------------
FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=builder /src/target/release/rv32-studio /usr/local/bin/rv32-studio
USER nonroot
EXPOSE 8080
# La imagen no tiene shell ni curl: el propio binario consulta /api/health.
HEALTHCHECK --interval=30s --timeout=3s --start-period=2s --retries=3 \
    CMD ["/usr/local/bin/rv32-studio", "healthcheck", "--port", "8080"]
ENTRYPOINT ["/usr/local/bin/rv32-studio"]
CMD ["serve", "--host", "0.0.0.0", "--port", "8080"]
