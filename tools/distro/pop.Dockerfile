# Ubuntu 24.04 with Pop!_OS's repository on top: where the .deb is built.
# There is no official Pop!_OS container image.
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
COPY pop-repo.sh /tmp/pop-repo.sh
RUN sh /tmp/pop-repo.sh && rm -rf /var/lib/apt/lists/* /tmp/pop-repo.sh
