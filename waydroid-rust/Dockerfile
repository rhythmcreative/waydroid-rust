ARG BUILD_FROM=ghcr.io/home-assistant/base-debian:bookworm

################################ build ################################
FROM rust:1-slim-bookworm AS build
RUN rustup target add "$(uname -m)-unknown-linux-musl"
WORKDIR /src
COPY shims ./shims
RUN mkdir -p /out \
    && gcc -shared -fPIC -O2 shims/libcage_root_bypass.c -o /out/libcage_root_bypass.so \
    # Loaded by Android's linker: must not depend on glibc
    && gcc -shared -fPIC -O2 -nostdlib shims/libcap_shim.c -o /out/libcap_shim.so

# Dependencies first, so that they are cached between source changes
COPY kioskd/Cargo.toml kioskd/Cargo.lock ./kioskd/
WORKDIR /src/kioskd
RUN mkdir -p src/bin && echo 'fn main(){}' | tee src/main.rs > src/bin/lmkd.rs \
    && cargo build --release --locked --target "$(uname -m)-unknown-linux-musl"
COPY kioskd/src ./src
RUN touch src/main.rs src/bin/lmkd.rs \
    && cargo build --release --locked --target "$(uname -m)-unknown-linux-musl" \
    && cp target/*-unknown-linux-musl/release/kioskd target/*-unknown-linux-musl/release/lmkd /out/

############################### runtime ###############################
FROM $BUILD_FROM
ENV DEBIAN_FRONTEND=noninteractive

# Backports provide a Mesa new enough for the Raspberry Pi 5 (V3D 7.1)
RUN echo "deb http://deb.debian.org/debian bookworm-backports main" > /etc/apt/sources.list.d/backports.list \
    && apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && curl -fsSL https://repo.waydro.id/waydroid.gpg -o /usr/share/keyrings/waydroid.gpg \
    && echo "deb [signed-by=/usr/share/keyrings/waydroid.gpg] https://repo.waydro.id/ bookworm main" > /etc/apt/sources.list.d/waydroid.list \
    && apt-get update && apt-get install -y --no-install-recommends \
        cage xwayland seatd libinput10 grim \
        waydroid lxc dnsmasq iptables nftables iproute2 kmod procps \
        dbus pulseaudio-utils alsa-utils \
    && apt-get install -y -t bookworm-backports --no-install-recommends \
        libdrm2 libgl1-mesa-dri libegl-mesa0 libgbm1 \
    && rm -rf /var/lib/apt/lists/* \
    # DNS is handled by the DHCP option; port 53 belongs to the host
    && sed -i \
        -e 's/dnsmasq \$LXC_DHCP_CONFILE_ARG/dnsmasq --port=0 --dhcp-option=6,1.1.1.1,8.8.8.8 $LXC_DHCP_CONFILE_ARG/' \
        -e 's|echo 1 > /proc/sys/net/ipv4/ip_forward|echo 1 > /proc/sys/net/ipv4/ip_forward 2>/dev/null \|\| true|' \
        -e 's/LXC_USE_NFT="false"/LXC_USE_NFT="true"/' \
        /usr/lib/waydroid/data/scripts/waydroid-net.sh

COPY id.waydro.Session.conf /etc/dbus-1/system.d/id.waydro.Session.conf
COPY --from=build /out/kioskd /usr/local/bin/kioskd
COPY --from=build /out/lmkd /out/libcap_shim.so /out/libcage_root_bypass.so /usr/lib/kiosk/

# kioskd is its own init: skips the ~5 s the base image's s6-overlay takes
ENTRYPOINT ["/usr/local/bin/kioskd"]
CMD []
