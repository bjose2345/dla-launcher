# The mini player's window checks (run.sh). Ubuntu 24.04 is the oldest system
# the Linux packages support; the program is mounted, not built here, so only
# its run-time libraries are installed: what it links, the Vulkan and EGL
# loaders with Mesa's software drivers, and the fonts. The rest is the test
# bench: a dummy X server, two window managers, a terminal and probes.
FROM ubuntu:24.04
RUN apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      libxcb1 libxkbcommon0 libxkbcommon-x11-0 \
      libvulkan1 mesa-vulkan-drivers libegl1 libegl-mesa0 libgl1-mesa-dri \
      fonts-dejavu-core fonts-noto-cjk \
      xserver-xorg-core xserver-xorg-video-dummy x11-xkb-utils xkb-data \
      x11-utils x11-xserver-utils xdotool xterm imagemagick \
      mutter openbox dbus-daemon python3 procps \
 && rm -rf /var/lib/apt/lists/*
