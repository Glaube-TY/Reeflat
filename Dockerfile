FROM scratch AS service
COPY --chown=65532:65532 deploy/volumes/ /
COPY target/x86_64-unknown-linux-musl/release/reeflat-server /reeflat-server

USER 65532:65532
VOLUME ["/data", "/config"]
ENV REEFLAT_SETTINGS=/config/installation
ENV REEFLAT_BIND=0.0.0.0:8787
EXPOSE 8787
HEALTHCHECK --interval=30s --timeout=8s --start-period=30s --retries=3 CMD ["/reeflat-server", "--healthcheck"]
ENTRYPOINT ["/reeflat-server"]

FROM service AS hub
CMD ["--hub"]

FROM service AS workbench
COPY apps/ui/dist/web/inventory.json /inventory.json
COPY apps/ui/dist/web/Reeflat/ /web/
ENV REEFLAT_WEB=/web
CMD ["--workbench"]
