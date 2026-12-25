# The server alone, without a system around it. The build machine puts teamsay-server and an
# empty directory "data" beside this file: see .github/workflows/build.yml.
FROM scratch
LABEL org.opencontainers.image.source=https://github.com/aloky/teamsay \
      org.opencontainers.image.description="TeamSay voice chat server" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"
COPY teamsay-server /usr/local/bin/teamsay-server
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
