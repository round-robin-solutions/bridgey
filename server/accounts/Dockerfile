# syntax=docker/dockerfile:1.7
# bridgey-accounts, the service behind optional accounts (server/accounts/README.md). The Rust build runs natively and
# cross-compiles to a static musl binary with cargo-zigbuild, so nothing is emulated. Context: the repository root.
FROM --platform=$BUILDPLATFORM ghcr.io/rust-cross/cargo-zigbuild:0.25.1 AS build
ARG TARGETARCH
WORKDIR /src
COPY rust/ rust/
RUN case "$TARGETARCH" in \
      arm64) target=aarch64-unknown-linux-musl ;; \
      amd64) target=x86_64-unknown-linux-musl ;; \
      *) echo "unsupported architecture $TARGETARCH" >&2; exit 1 ;; \
    esac \
 && rustup target add "$target" \
 && cd rust \
 && cargo zigbuild --release --locked -p bridgey-accounts --target "$target" \
 && install -D "target/$target/release/bridgey-accounts" /out/bridgey-accounts

FROM scratch
COPY --from=build /out/bridgey-accounts /bridgey-accounts
USER 65534:65534
EXPOSE 8080 8081
HEALTHCHECK --interval=30s --timeout=10s --start-period=30s --start-interval=5s CMD ["/bridgey-accounts", "--health"]
ENTRYPOINT ["/bridgey-accounts"]
CMD ["serve"]
