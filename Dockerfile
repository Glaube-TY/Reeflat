FROM scratch
COPY --chmod=0755 target/x86_64-unknown-linux-musl/release/reeflat-server /reeflat-server
COPY apps/ui/dist/web/Reeflat/ /web/
ENV REEFLAT_WEB=/web REEFLAT_SPACE=/data REEFLAT_BIND=0.0.0.0:8080 REEFLAT_PLUGIN=/extensions
EXPOSE 8080
ENTRYPOINT ["/reeflat-server"]
