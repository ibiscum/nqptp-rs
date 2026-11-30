FROM debian:trixie-slim

ENV container=docker

RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
       systemd systemd-sysv iproute2 file \
    && useradd --system --user-group --no-create-home --shell /usr/sbin/nologin nqptp

STOPSIGNAL SIGRTMIN+3
CMD ["/sbin/init"]
