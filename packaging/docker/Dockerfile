# The server alone, without a system around it. build.sh puts amd64/teamsay-server,
# arm64/teamsay-server and an empty directory "data" beside this file.
FROM scratch
ARG TARGETARCH
LABEL org.opencontainers.image.source=https://github.com/aloky/teamsay \
      org.opencontainers.image.description="TeamSay voice chat server" \
      org.opencontainers.image.vendor="novo.kg" \
      org.opencontainers.image.url=https://teamsay.novo.kg \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"
COPY $TARGETARCH/teamsay-server /usr/local/bin/teamsay-server
# A new volume takes over the owner of this directory.
COPY --chown=65532:65532 data /data
USER 65532:65532
# The commands look for ./data unless told otherwise.
WORKDIR /
VOLUME /data
EXPOSE 7443/udp
STOPSIGNAL SIGINT
ENTRYPOINT ["/usr/local/bin/teamsay-server"]
CMD ["serve"]
