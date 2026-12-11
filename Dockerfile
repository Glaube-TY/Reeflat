FROM node:26.13.0-bookworm-slim AS web-build
WORKDIR /src
COPY . .
RUN npm install --global npm@12.2.2 && npm ci --ignore-scripts
ARG REEFLAT_BUILD_REVISION
RUN node tool/app-version.mjs --go-ldflags > /tmp/reeflat-go-version \
    && REEFLAT_BUILD_REVISION="$REEFLAT_BUILD_REVISION" npm run build:web \
    && node tool/build-platform-builtins.mjs --write

FROM golang:1.27.5-bookworm AS kernel-build
WORKDIR /src
COPY kernel/go.mod kernel/go.sum ./kernel/
RUN cd kernel && go mod download
COPY kernel ./kernel
COPY --from=web-build /src/kernel/builtin/registry_gen.go ./kernel/builtin/registry_gen.go
COPY --from=web-build /tmp/reeflat-go-version /tmp/reeflat-go-version
RUN mkdir -p /out/data && cd kernel && CGO_ENABLED=0 go build -trimpath -ldflags="-s -w $(cat /tmp/reeflat-go-version)" -o /out/reeflat-kernel ./cmd/reeflat-kernel

FROM scratch
WORKDIR /app
COPY --from=kernel-build /out/reeflat-kernel /app/reeflat-kernel
COPY --from=kernel-build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=kernel-build --chown=65532:65532 /out/data /data
COPY --from=web-build /src/apps/web/build /app/web
COPY kernel/THIRD_PARTY_NOTICES.txt /app/licenses/kernel.txt
USER 65532:65532
VOLUME ["/data"]
EXPOSE 8787 8080
HEALTHCHECK --interval=30s --timeout=8s --start-period=30s --retries=3 CMD ["/app/reeflat-kernel", "--healthcheck"]
ENTRYPOINT ["/app/reeflat-kernel"]
CMD ["--backend=docker", "--root=/data/root", "--auto-create", "--http-addr=0.0.0.0:8787", "--web-dir=/app/web"]
